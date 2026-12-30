//! The control plane's database: one SQLite file under the data directory (SANDBAR_HOME, else the platform's data directory; see cli::paths).
//! Three ledger tables exactly as the system model lists them: project, task, activity.
//! Plus two session tables (`session`, `session_message`): product state, not ledger facts
//! (12-sessions). Facts are append-only (activity); the task row stores what the task IS plus the landing
//! facts (`worktrees[].commit`, `close_state`), never its state: state is derived.
#![allow(unreachable_pub)]
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

mod blocking;
mod bot_work;
mod pr_tracks;
mod queue;
mod rows;
mod schema;
mod sessions;
mod subscriptions;

pub use pr_tracks::PrTrackRow;
pub use queue::FrontMove;

pub use blocking::Blocking;
pub use bot_work::BotWorkTask;
pub use rows::{ActivityRow, AttachmentRow, Handover, OwnedWaitRow, ProjectRow, SessionMessageRow, SessionRow, SubscriptionLogRow, SubscriptionRow, TaskEventRow, TaskNoteRow, TaskRow};
pub use schema::SCHEMA;

#[derive(Clone)]
pub struct Store {
    pub path: String,
    conn: Arc<Mutex<Connection>>,
    readers: Option<Arc<ReadPool>>,
    #[allow(dead_code)]
    runtime_thread_calls: Arc<std::sync::atomic::AtomicUsize>,
    pub(crate) pr_track_queries: Arc<std::sync::atomic::AtomicUsize>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").field("path", &self.path).finish()
    }
}

struct ReadPool {
    path: String,
    flags: rusqlite::OpenFlags,
    connections: Mutex<Readers>,
    returned: Condvar,
    wait_ms: AtomicU64,
}

struct Readers {
    idle: Vec<Connection>,
    open: usize,
    waiting: usize,
}

pub const READ_POOL_IDLE: usize = 8;
pub const READ_POOL_MAX: usize = 32;
const READ_POOL_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
pub struct DbConnections {
    pub open: usize,
    pub idle: usize,
    pub waiting: usize,
    pub cap: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadersBusy {
    pub open: usize,
    pub waited: Option<Duration>,
}

impl std::fmt::Display for ReadersBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.waited {
            Some(waited) => write!(f, "all {} read connections are checked out and none came back within {} ms", self.open, waited.as_millis()),
            None => write!(f, "all {} read connections are checked out and this read does not wait for one", self.open),
        }
    }
}

impl std::error::Error for ReadersBusy {}

impl std::fmt::Debug for ReadPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (open, idle) = self.connections.lock().map(|r| (r.open, r.idle.len())).unwrap_or((0, 0));
        f.debug_struct("ReadPool").field("path", &self.path).field("open", &open).field("idle", &idle).finish()
    }
}

impl ReadPool {
    fn new(path: String, flags: rusqlite::OpenFlags) -> ReadPool {
        ReadPool { path, flags, connections: Mutex::new(Readers { idle: Vec::new(), open: 0, waiting: 0 }), returned: Condvar::new(), wait_ms: AtomicU64::new(READ_POOL_WAIT.as_millis() as u64) }
    }

    fn wait(&self) -> Duration {
        Duration::from_millis(self.wait_ms.load(Ordering::Relaxed))
    }

    fn open(&self) -> anyhow::Result<Connection> {
        let c = Connection::open_with_flags(&self.path, self.flags)
            .with_context(|| format!("cannot open a reader for {}", self.path))?;
        c.busy_timeout(std::time::Duration::from_millis(5000))?;
        Ok(c)
    }

    fn checkout(&self) -> anyhow::Result<Connection> {
        let mut held = self.connections.lock().unwrap();
        let waited = store_thread::may_wait().then(|| self.wait());
        let until = Instant::now() + waited.unwrap_or_default();
        loop {
            if let Some(c) = held.idle.pop() {
                return Ok(c);
            }
            if held.open < READ_POOL_MAX {
                held.open += 1;
                drop(held);
                return match self.open() {
                    Ok(c) => Ok(c),
                    Err(e) => {
                        self.closed();
                        Err(e)
                    }
                };
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ReadersBusy { open: held.open, waited }.into());
            }
            held.waiting += 1;
            let (again, _) = self.returned.wait_timeout(held, left).unwrap();
            held = again;
            held.waiting -= 1;
        }
    }

    fn checkin(&self, c: Connection) {
        let mut held = self.connections.lock().unwrap();
        if held.idle.len() < READ_POOL_IDLE {
            held.idle.push(c);
            drop(held);
            self.returned.notify_one();
            return;
        }
        drop(held);
        drop(c);
        self.closed();
    }

    fn closed(&self) {
        self.connections.lock().unwrap().open -= 1;
        self.returned.notify_one();
    }

    fn census(&self) -> DbConnections {
        let held = self.connections.lock().unwrap();
        DbConnections { open: held.open + 1, idle: held.idle.len(), waiting: held.waiting, cap: READ_POOL_MAX + 1 }
    }
}

enum ReadConn<'a> {
    Shared(std::sync::MutexGuard<'a, Connection>),
    Read { pool: &'a ReadPool, conn: Option<Connection> },
}

impl std::ops::Deref for ReadConn<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        match self {
            ReadConn::Shared(c) => c,
            ReadConn::Read { conn, .. } => conn.as_ref().expect("a read connection is present until it is returned"),
        }
    }
}

impl Drop for ReadConn<'_> {
    fn drop(&mut self) {
        if let ReadConn::Read { pool, conn } = self {
            if let Some(c) = conn.take() {
                pool.checkin(c);
            }
        }
    }
}

const TASK_COLS: &str = "id, project, created_by, owner, created_at, tags, title, desc, spec_files, model_overrides, workflow, workflow_id, worktrees, rounds, close_state, modified_at, interrupts, bases";

const SESSION_COLS: &str = "id, project, role, title, model, thinking, permission, created_at, ended_at, agent_session, gateway_token_id, api_token_hash, kind, path, bot_name, bot_goal, history_window, history_refresh, ended_reason, reopened_as, handover, bot_goal_at";

fn j(v: Value) -> String {
    v.to_string()
}

fn pj(s: String) -> Value {
    serde_json::from_str(&s).unwrap_or(Value::Null)
}

fn row_to_task(r: &rusqlite::Row) -> rusqlite::Result<TaskRow> {
    Ok(TaskRow {
        id: r.get(0)?,
        project: r.get(1)?,
        created_by: r.get(2)?,
        owner: r.get(3)?,
        created_at: r.get(4)?,
        tags: pj(r.get(5)?),
        title: r.get(6)?,
        desc: r.get(7)?,
        spec_files: pj(r.get(8)?),
        model_overrides: pj(r.get(9)?),
        workflow: r.get(10)?,
        workflow_id: r.get(11)?,
        worktrees: pj(r.get(12)?),
        rounds: r.get(13)?,
        close_state: r.get(14)?,
        modified_at: r.get(15)?,
        interrupts: r.get(16)?,
        bases: r.get::<_, Option<String>>(17)?.map(pj).unwrap_or(Value::Null),
    })
}

fn row_to_activity(r: &rusqlite::Row) -> rusqlite::Result<ActivityRow> {
    Ok(ActivityRow {
        id: r.get(0)?,
        task_id: r.get(1)?,
        kind: r.get(2)?,
        round: r.get(3)?,
        started_at: r.get(4)?,
        elapsed_s: r.get(5)?,
        tokens: r.get::<_, Option<String>>(6)?.map(pj),
        turns: r.get(7)?,
        status: r.get(8)?,
        result: r.get::<_, Option<String>>(9)?.map(pj),
        attempts: r.get(10)?,
        reason: r.get(11)?,
        attempt: r.get(12)?,
    })
}

const ACT_COLS: &str = "id, task_id, kind, round, started_at, elapsed_s, tokens, turns, status, result, attempts, reason, attempt";

/// RFC 3339 UTC timestamp.
pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn start_slot_row(c: &Connection, task: &str, round: i64, running: i64, max: i64) -> anyhow::Result<()> {
    let since = now();
    let result = j(serde_json::json!({"round": round, "running": running, "max": max, "place": 0, "since": since}));
    c.execute(
        "INSERT INTO activity(task_id, kind, round, started_at, status, result) VALUES (?1, 'slot', ?2, ?3, 'started', ?4)",
        params![task, round, since, result.as_str()],
    )?;
    Ok(())
}

fn running_tasks_at(c: &Connection, project: &str, owner: &str, except: &str) -> rusqlite::Result<i64> {
    c.query_row(
        "SELECT COUNT(*) FROM task t WHERE t.project = ?1 AND t.owner = ?2 AND t.close_state IS NULL AND t.id <> ?3
         AND NOT EXISTS (SELECT 1 FROM activity a WHERE a.task_id = t.id AND a.kind = 'approval' AND a.status IS NULL)
         AND NOT EXISTS (SELECT 1 FROM activity a WHERE a.task_id = t.id AND a.kind = 'slot' AND a.status IS NULL)
         AND NOT EXISTS (SELECT 1 FROM activity p WHERE p.task_id = t.id AND p.id = (SELECT MAX(id) FROM activity WHERE task_id = t.id) AND p.kind = 'pr_poll' AND NOT EXISTS (SELECT 1 FROM activity r WHERE r.task_id = t.id AND r.kind IN ('agent', 'review') AND r.status IS NULL))",
        params![project, owner, except],
        |r| r.get(0),
    )
}

fn front_of(result: Option<&str>) -> Option<Value> {
    result.map(str::to_owned).map(pj).and_then(|v| v.get("front").cloned()).filter(|f| f.is_array())
}

fn queue_result(round: i64, running: i64, max: i64, place: i64, since: &str, front: Option<Value>) -> String {
    let mut v = serde_json::json!({"round": round, "running": running, "max": max, "place": place, "since": since});
    if let Some(front) = front {
        v["front"] = front;
    }
    j(v)
}

pub(crate) const REWORK_SLOT_PRIORITY: i64 = 1;

fn round_slot_at(c: &Connection, task: &str, project: &str, owner: &str, max: i64, round: i64) -> anyhow::Result<crate::types::RoundSlotOut> {
    let tier = if round > 1 { REWORK_SLOT_PRIORITY } else { 0 };
    let existing: Option<(i64, String, i64, Option<String>)> = c
        .query_row(
            "SELECT id, started_at, COALESCE(priority, 0), result FROM activity WHERE task_id = ?1 AND kind = 'slot' AND status IS NULL ORDER BY id DESC LIMIT 1",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let priority = existing.as_ref().map(|(_, _, p, _)| (*p).max(tier)).unwrap_or(tier);
    let running = running_tasks_at(c, project, owner, task)?;
    let ahead: i64 = match &existing {
        Some((id, _, _, _)) => c.query_row(
            "SELECT COUNT(*) FROM activity a JOIN task t ON t.id = a.task_id WHERE a.kind = 'slot' AND a.status IS NULL
             AND t.project = ?1 AND t.owner = ?2 AND t.close_state IS NULL AND (a.priority > ?4 OR (a.priority = ?4 AND a.id < ?3))",
            params![project, owner, id, priority],
            |r| r.get(0),
        )?,
        None => c.query_row(
            "SELECT COUNT(*) FROM activity a JOIN task t ON t.id = a.task_id WHERE a.kind = 'slot' AND a.status IS NULL
             AND t.project = ?1 AND t.owner = ?2 AND t.close_state IS NULL AND (a.priority > ?4 OR (a.priority = ?4 AND a.task_id <> ?3))",
            params![project, owner, task, priority],
            |r| r.get(0),
        )?,
    };
    let place = ahead + 1;
    if running < max && ahead == 0 {
        match existing {
            Some((id, _, _, _)) => {
                c.execute("UPDATE activity SET status = 'started', priority = MAX(priority, ?2), reason = NULL WHERE id = ?1", params![id, tier])?;
            }
            None => start_slot_row(c, task, round, running, max)?,
        }
        return Ok(crate::types::RoundSlotOut {
            started: true,
            waited: existing.is_some(),
            running,
            max,
            reason: String::new(),
            place: 0,
            since: None,
        });
    }
    let since = existing.as_ref().map(|(_, at, _, _)| at.clone()).unwrap_or_else(now);
    let reason = queue_reason(place, running, max, &since);
    let result = queue_result(round, running, max, place, &since, front_of(existing.as_ref().and_then(|(_, _, _, r)| r.as_deref())));
    match existing {
        Some((id, _, _, _)) => {
            c.execute("UPDATE activity SET priority = MAX(priority, ?4), reason = ?2, result = ?3 WHERE id = ?1", params![id, reason.as_str(), result.as_str(), tier])?;
        }
        None => {
            c.execute(
                "INSERT INTO activity(task_id, kind, round, started_at, result, reason, priority) VALUES (?1, 'slot', ?2, ?3, ?4, ?5, ?6)",
                params![task, round, since, result.as_str(), reason.as_str(), tier],
            )?;
        }
    }
    Ok(crate::types::RoundSlotOut { started: false, waited: true, running, max, reason, place, since: Some(since) })
}

fn close_slot_rows(c: &Connection, task: &str, status: &str) -> anyhow::Result<usize> {
    Ok(c.execute("UPDATE activity SET status = ?2 WHERE task_id = ?1 AND kind = 'slot' AND status IS NULL", params![task, status])?)
}

fn queue_reason(place: i64, running: i64, max: i64, since: &str) -> String {
    let held = format!("{running} running, at most {max}");
    let line = format!("{} in line", crate::types::ordinal(place));
    match chrono::DateTime::parse_from_rfc3339(since) {
        Ok(at) => format!("queued since {}: {held} · {line}", at.with_timezone(&chrono::Local).format("%H:%M")),
        Err(_) => format!("queued: {held} · {line}"),
    }
}

/// The task's interruption counter, read inside the transaction that steps it.
fn count_interrupts(tx: &rusqlite::Transaction<'_>, task: &str) -> rusqlite::Result<i64> {
    tx.query_row("SELECT interrupts FROM task WHERE id = ?1", params![task], |r| r.get(0))
}

/// Add a column to an existing table when an older database lacks it. Returns whether the
/// column was added: a one-time backfill that follows the addition (see `backfill_task_owner`)
/// must run for the older database only, never every time a connection opens.
fn add_column_if_missing(c: &Connection, table: &str, column: &str, ty: &str) -> anyhow::Result<bool> {
    let mut st = c.prepare(&format!("PRAGMA table_info({table})"))?;
    let have = st.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<Vec<_>, _>>()?;
    drop(st);
    if !have.iter().any(|c| c == column) {
        c.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ty}"))?;
        return Ok(true);
    }
    Ok(false)
}

/// Add titles to sessions from before the title column existed, and keep open titles unique.
/// Every blank title gets a generated name; a duplicate open title (only possible in a
/// hand-edited database) gets a fresh one too. Then a partial unique index enforces the rule
/// for every writer.
fn migrate_session_titles(c: &Connection) -> anyhow::Result<()> {
    let rows: Vec<(String, String, Option<String>)> = {
        let mut st = c.prepare("SELECT id, title, ended_at FROM session ORDER BY created_at, id")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
    };
    let mut used: BTreeSet<String> = rows.iter().map(|(_, title, _)| title.trim()).filter(|t| !t.is_empty()).map(str::to_owned).collect();
    for (id, title, _ended) in &rows {
        if !title.trim().is_empty() {
            continue;
        }
        let generated = crate::names::generate(&used);
        c.execute("UPDATE session SET title = ?2 WHERE id = ?1", params![id, generated])?;
        used.insert(generated.clone());
    }
    let rows: Vec<(String, String, Option<String>)> = {
        let mut st = c.prepare("SELECT id, title, ended_at FROM session ORDER BY created_at, id")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
    };
    let mut open = BTreeSet::new();
    for (id, title, ended) in &rows {
        if ended.is_some() {
            continue;
        }
        if open.insert(title.clone()) {
            continue;
        }
        let generated = crate::names::generate(&used);
        c.execute("UPDATE session SET title = ?2 WHERE id = ?1", params![id, generated])?;
        used.insert(generated.clone());
        open.insert(generated);
    }
    c.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS session_open_title ON session(title) WHERE ended_at IS NULL")?;
    Ok(())
}

/// Backfill `task.owner` once, when the `owner` column is added to an older database: the
/// owner is the `created_by` only where that is a bare name (a bot), never `session:*` and
/// never `host`. Older rows keep NULL (a person's task).
///
/// It runs only on the open that adds the column. `owner IS NULL` is also the state a person
/// takes a task back to (261204-G4Os), so a backfill on every open would give a bot back the
/// tasks it opened as soon as the next connection is opened — the take-back would not stick.
fn backfill_task_owner(c: &Connection) -> anyhow::Result<()> {
    c.execute(
        "UPDATE task SET owner = created_by WHERE owner IS NULL AND created_by NOT LIKE 'session:%' AND created_by <> 'host' AND trim(created_by) <> ''",
        [],
    )?;
    Ok(())
}

fn restore_bot_targets(c: &Connection) -> anyhow::Result<usize> {
    let mut st = c.prepare("SELECT id, created_by, worktrees FROM task WHERE close_state IS NULL AND workflow <> 'merge' AND created_by NOT LIKE 'session:%' AND created_by <> 'host' AND trim(created_by) <> ''")?;
    let rows: Vec<(String, String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    drop(st);
    let mut restored = 0usize;
    for (id, created_by, worktrees) in rows {
        let Some(entries) = serde_json::from_str::<Value>(&worktrees).ok().and_then(|v| v.as_array().cloned()).filter(|a| !a.is_empty()) else { continue };
        let target = crate::types::bot_branch(created_by.trim());
        if entries.iter().all(|w| w.get("branch").and_then(Value::as_str) == Some(target.as_str())) {
            continue;
        }
        let moved: Vec<Value> = entries.into_iter().map(|mut w| {
            if w.is_object() {
                w["branch"] = Value::String(target.clone());
            }
            w
        }).collect();
        c.execute("UPDATE task SET worktrees = ?2 WHERE id = ?1", params![id, j(Value::Array(moved))])?;
        restored += 1;
    }
    Ok(restored)
}

fn migrate_landing_targets(c: &Connection) -> anyhow::Result<()> {
    let restored = restore_bot_targets(c).context("cannot give back the landing branch of the tasks a hand-back moved")?;
    if restored > 0 {
        eprintln!("[store] {restored} open task(s) a hand-back had moved onto the project's branch land on their bot's branch again");
    }
    Ok(())
}

mod store_thread {
    use std::cell::Cell;

    thread_local! {
        static ON_STORE_THREAD: Cell<bool> = const { Cell::new(false) };
        static CALLER_CAN_WAIT: Cell<bool> = const { Cell::new(false) };
    }

    pub struct Marked {
        previous_on: bool,
        previous_can_wait: bool,
    }

    impl Marked {
        pub fn enter(can_wait: bool) -> Marked {
            Marked {
                previous_on: ON_STORE_THREAD.with(|f| f.replace(true)),
                previous_can_wait: CALLER_CAN_WAIT.with(|f| f.replace(can_wait)),
            }
        }
    }

    impl Drop for Marked {
        fn drop(&mut self) {
            ON_STORE_THREAD.with(|f| f.set(self.previous_on));
            CALLER_CAN_WAIT.with(|f| f.set(self.previous_can_wait));
        }
    }

    pub fn marked() -> bool {
        ON_STORE_THREAD.with(Cell::get)
    }

    pub fn may_wait() -> bool {
        if marked() {
            CALLER_CAN_WAIT.with(Cell::get)
        } else {
            tokio::runtime::Handle::try_current().is_err()
        }
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub struct HeldReader<'a>(Option<ReadConn<'a>>);

#[cfg(test)]
impl Store {
    pub fn hold_a_reader(&self) -> anyhow::Result<HeldReader<'_>> {
        Ok(HeldReader(if self.readers.is_some() { Some(self.read_conn()?) } else { None }))
    }
}

#[cfg(test)]
mod runtime_guard;

impl Store {
    pub fn open(dir: &Path) -> anyhow::Result<Store> {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        let path = dir.join("sandbar.db");
        let conn = Connection::open(&path).with_context(|| format!("cannot open {}", path.display()))?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000; PRAGMA foreign_keys = ON;")?;
        conn.execute_batch(SCHEMA)?;
        add_column_if_missing(&conn, "activity", "result", "TEXT")?;
        add_column_if_missing(&conn, "activity", "attempts", "INTEGER")?;
        add_column_if_missing(&conn, "activity", "reason", "TEXT")?;
        add_column_if_missing(&conn, "activity", "attempt", "INTEGER")?;
        add_column_if_missing(&conn, "activity", "priority", "INTEGER NOT NULL DEFAULT 0")?;
        add_column_if_missing(&conn, "session_message", "context", "TEXT")?;
        add_column_if_missing(&conn, "session", "api_token_hash", "TEXT")?;
        add_column_if_missing(&conn, "session", "model", "TEXT NOT NULL DEFAULT ''")?;
        add_column_if_missing(&conn, "session", "thinking", "TEXT NOT NULL DEFAULT 'medium'")?;
        add_column_if_missing(&conn, "session", "permission", "TEXT NOT NULL DEFAULT 'workspace-write'")?;
        add_column_if_missing(&conn, "session_attachment", "from_side", "TEXT NOT NULL DEFAULT 'person'")?;
        add_column_if_missing(&conn, "session_attachment", "note", "TEXT")?;
        add_column_if_missing(&conn, "session_attachment", "source", "TEXT")?;
        add_column_if_missing(&conn, "session_message", "model", "TEXT")?;
        add_column_if_missing(&conn, "session_message", "attachments", "TEXT")?;
        add_column_if_missing(&conn, "session_message", "history_cap", "INTEGER")?;
        add_column_if_missing(&conn, "session_message", "history_dropped", "INTEGER")?;
        add_column_if_missing(&conn, "session_message", "source", "TEXT")?;
        add_column_if_missing(&conn, "session", "title", "TEXT NOT NULL DEFAULT ''")?;
        add_column_if_missing(&conn, "session", "kind", "TEXT NOT NULL DEFAULT 'chat'")?;
        add_column_if_missing(&conn, "session", "path", "TEXT")?;
        add_column_if_missing(&conn, "task", "interrupts", "INTEGER NOT NULL DEFAULT 0")?;
        add_column_if_missing(&conn, "project", "declaration", "TEXT")?;
        add_column_if_missing(&conn, "task", "bases", "TEXT")?;
        add_column_if_missing(&conn, "session", "delivery_mode", "TEXT NOT NULL DEFAULT 'off'")?;
        add_column_if_missing(&conn, "task", "jira", "TEXT")?;
        add_column_if_missing(&conn, "task", "delivery_mode", "TEXT")?;
        add_column_if_missing(&conn, "pr_tracks", "last_event_key", "TEXT NOT NULL DEFAULT ''")?;
        let owner_added = add_column_if_missing(&conn, "task", "owner", "TEXT")?;
        add_column_if_missing(&conn, "session", "bot_name", "TEXT")?;
        add_column_if_missing(&conn, "session", "bot_goal", "TEXT")?;
        add_column_if_missing(&conn, "session", "history_window", "INTEGER")?;
        add_column_if_missing(&conn, "session", "history_refresh", "INTEGER")?;
        add_column_if_missing(&conn, "session", "ended_reason", "TEXT")?;
        add_column_if_missing(&conn, "session", "reopened_as", "TEXT")?;
        add_column_if_missing(&conn, "session", "handover", "TEXT")?;
        add_column_if_missing(&conn, "session", "bot_goal_at", "TEXT")?;
        add_column_if_missing(&conn, "subscription", "open_event_ids", "TEXT NOT NULL DEFAULT ''")?;
        add_column_if_missing(&conn, "subscription", "looked_at", "TEXT")?;
        if owner_added {
            backfill_task_owner(&conn)?;
        }
        migrate_landing_targets(&conn)?;
        migrate_session_titles(&conn)?;
        conn.execute_batch("DROP INDEX IF EXISTS session_bot_name; CREATE UNIQUE INDEX IF NOT EXISTS session_open_bot_name ON session(project, bot_name) WHERE kind = 'bot' AND bot_name IS NOT NULL AND ended_at IS NULL")?;
        let path = path.to_string_lossy().into_owned();
        let readers = ReadPool::new(path.clone(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX);
        Ok(Store { path, conn: Arc::new(Mutex::new(conn)), readers: Some(Arc::new(readers)), runtime_thread_calls: Default::default(), pr_track_queries: Default::default() })
    }

    /// Open the database read-only (the command line listing projects while `serve` runs).
    /// A missing file is an empty store.
    pub fn open_read_only(dir: &Path) -> anyhow::Result<Store> {
        let path = dir.join("sandbar.db");
        if !path.is_file() {
            let conn = Connection::open_in_memory()?;
            conn.execute_batch(SCHEMA)?;
            return Ok(Store { path: path.to_string_lossy().into_owned(), conn: Arc::new(Mutex::new(conn)), readers: None, runtime_thread_calls: Default::default(), pr_track_queries: Default::default() });
        }
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(&path, flags)?;
        conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
        let path = path.to_string_lossy().into_owned();
        let readers = ReadPool::new(path.clone(), flags);
        Ok(Store { path, conn: Arc::new(Mutex::new(conn)), readers: Some(Arc::new(readers)), runtime_thread_calls: Default::default(), pr_track_queries: Default::default() })
    }

    fn read_conn(&self) -> anyhow::Result<ReadConn<'_>> {
        #[cfg(test)]
        runtime_guard::note(self);
        match &self.readers {
            Some(pool) => Ok(ReadConn::Read { pool, conn: Some(pool.checkout()?) }),
            None => Ok(ReadConn::Shared(self.conn.lock().unwrap())),
        }
    }

    pub fn reopen(&self) -> anyhow::Result<Store> {
        Ok(self.clone())
    }

    pub fn db_connections(&self) -> DbConnections {
        match &self.readers {
            Some(pool) => pool.census(),
            None => DbConnections { open: 1, idle: 0, waiting: 0, cap: 1 },
        }
    }

    #[cfg(test)]
    pub fn set_read_wait(&self, wait: Duration) {
        if let Some(pool) = &self.readers {
            pool.wait_ms.store(wait.as_millis() as u64, Ordering::Relaxed);
        }
    }

    fn write_conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        #[cfg(test)]
        runtime_guard::note(self);
        self.conn.lock().unwrap()
    }

    #[cfg(test)]
    pub fn runtime_thread_calls(&self) -> usize {
        self.runtime_thread_calls.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    pub fn reset_runtime_thread_calls(&self) {
        self.runtime_thread_calls.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(test)]
    pub fn lock_writer(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap()
    }

    pub fn projects(&self) -> anyhow::Result<Vec<ProjectRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, workspace, created_at, last_opened_at FROM project ORDER BY id")?;
        let rows = st.query_map([], |r| Ok(ProjectRow { id: r.get(0)?, workspace: r.get(1)?, created_at: r.get(2)?, last_opened_at: r.get(3)? }))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn project_declaration(&self, id: &str) -> anyhow::Result<Option<String>> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT declaration FROM project WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0)).optional()?.flatten())
    }

    pub fn set_project_declaration(&self, id: &str, declaration: Option<&str>) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE project SET declaration = ?2 WHERE id = ?1", params![id, declaration])?;
        Ok(())
    }

    // ---- project -------------------------------------------------------

    pub fn upsert_project(&self, id: &str, workspace: &str) -> anyhow::Result<ProjectRow> {
        let c = self.write_conn();
        let t = now();
        c.execute(
            "INSERT INTO project(id, workspace, created_at, last_opened_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT(id) DO UPDATE SET workspace = excluded.workspace, last_opened_at = excluded.last_opened_at",
            params![id, workspace, t],
        )?;
        Ok(self.project_with(&c, id)?.context("project vanished after upsert")?)
    }

    pub fn project(&self, id: &str) -> anyhow::Result<Option<ProjectRow>> {
        let c = self.read_conn()?;
        self.project_with(&c, id)
    }

    fn project_with(&self, c: &Connection, id: &str) -> anyhow::Result<Option<ProjectRow>> {
        let mut st = c.prepare("SELECT id, workspace, created_at, last_opened_at FROM project WHERE id = ?1")?;
        let mut rows = st.query([&id])?;
        Ok(match rows.next()? {
            Some(r) => Some(ProjectRow { id: r.get(0)?, workspace: r.get(1)?, created_at: r.get(2)?, last_opened_at: r.get(3)? }),
            None => None,
        })
    }

    /// Remove the project row. Refused (false) while it has an open task.
    pub fn delete_project(&self, id: &str) -> anyhow::Result<bool> {
        let c = self.write_conn();
        let open: i64 = c.query_row("SELECT COUNT(*) FROM task WHERE project = ?1 AND close_state IS NULL", [id], |r| r.get(0))?;
        if open > 0 {
            return Ok(false);
        }
        c.execute("DELETE FROM project WHERE id = ?1", [id])?;
        Ok(true)
    }

    // ---- task ------------------------------------------------------------

    /// Insert the task row. A primary-key collision is an insert error: the caller redraws the id.
    pub fn insert_task(&self, t: &TaskRow) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute(
            "INSERT INTO task(id, project, created_by, owner, created_at, tags, title, desc, spec_files, model_overrides, workflow, workflow_id, worktrees, rounds, close_state, modified_at, interrupts, bases)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            params![
                t.id, t.project, t.created_by, t.owner, t.created_at, j(t.tags.clone()), t.title, t.desc,
                j(t.spec_files.clone()), j(t.model_overrides.clone()), t.workflow, t.workflow_id,
                j(t.worktrees.clone()), t.rounds, t.close_state, t.modified_at, t.interrupts,
                t.bases.as_object().filter(|o| !o.is_empty()).map(|_| j(t.bases.clone()))
            ],
        )?;
        Ok(())
    }

    pub fn set_workflow_id(&self, id: &str, workflow_id: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE task SET workflow_id = ?2, modified_at = ?3 WHERE id = ?1", params![id, workflow_id, now()])?;
        Ok(())
    }

    pub fn set_desc(&self, id: &str, desc: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        let n = c.execute("UPDATE task SET desc = ?2, modified_at = ?3 WHERE id = ?1", params![id, desc, now()])?;
        if n == 0 {
            bail!("task {id} not found");
        }
        Ok(())
    }

    pub fn task(&self, id: &str) -> anyhow::Result<Option<TaskRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {TASK_COLS} FROM task WHERE id = ?1"))?;
        let mut rows = st.query([&id])?;
        Ok(match rows.next()? { Some(r) => Some(row_to_task(r)?), None => None })
    }

    pub fn append_note(&self, task_id: &str, actor: &str, text: &str) -> anyhow::Result<TaskNoteRow> {
        let c = self.write_conn();
        let at = now();
        c.execute("INSERT INTO task_note(task_id, actor, at, text) VALUES (?1, ?2, ?3, ?4)", params![task_id, actor, at, text])?;
        Ok(TaskNoteRow { id: c.last_insert_rowid(), task_id: task_id.to_owned(), actor: actor.to_owned(), at, text: text.to_owned() })
    }

    pub fn notes_of(&self, task_id: &str) -> anyhow::Result<Vec<TaskNoteRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT id, task_id, actor, at, text FROM task_note WHERE task_id = ?1 ORDER BY id")?;
        let rows = st.query_map([task_id], |r| {
            Ok(TaskNoteRow { id: r.get(0)?, task_id: r.get(1)?, actor: r.get(2)?, at: r.get(3)?, text: r.get(4)? })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Listing filter. Every field is optional; `state` is applied by the caller because
    /// state is derived (the row does not carry it).
    pub fn tasks(&self, project: Option<&str>, tags: Option<&[String]>, limit: usize) -> anyhow::Result<Vec<TaskRow>> {
        let c = self.read_conn()?;
        let mut sql = format!("SELECT {TASK_COLS} FROM task");
        let mut wh: Vec<String> = Vec::new();
        let mut p: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(pr) = project {
            wh.push(format!("project = ?{}", p.len() + 1));
            p.push(Box::new(pr.to_owned()));
        }
        for t in tags.unwrap_or(&[]) {
            // tags is a JSON array of strings; a tag matches when it appears as an element.
            wh.push(format!("EXISTS (SELECT 1 FROM json_each(task.tags) WHERE json_each.value = ?{})", p.len() + 1));
            p.push(Box::new(t.clone()));
        }
        if !wh.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&wh.join(" AND "));
        }
        sql.push_str(&format!(" ORDER BY created_at DESC, id DESC LIMIT {}", limit.min(1000)));
        let mut st = c.prepare(&sql)?;
        let refs: Vec<&dyn rusqlite::ToSql> = p.iter().map(|b| b.as_ref()).collect();
        let rows = st.query_map(refs.as_slice(), row_to_task)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Every task that is not closed (for reconciliation).
    pub fn open_tasks(&self) -> anyhow::Result<Vec<TaskRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {TASK_COLS} FROM task WHERE close_state IS NULL ORDER BY created_at"))?;
        let rows = st.query_map([], row_to_task)?;
        Ok(rows.into_iter().collect::<Result<Vec<_>, _>>()?)
    }

    /// Every gateway token id this database can prove it issued: the `token_id` an agent or
    /// review row recorded with its usage, a session row's current token, and the token ids
    /// on session messages. Reconciliation revokes only tokens it can match here (or to a
    /// task it knows), never a token that belongs to another control plane sharing the gateway.
    pub fn recorded_gateway_token_ids(&self) -> anyhow::Result<Vec<String>> {
        let c = self.read_conn()?;
        let mut ids = Vec::new();
        for sql in [
            "SELECT tokens FROM activity WHERE kind IN ('agent','review') AND tokens IS NOT NULL",
            "SELECT usage FROM session_message WHERE usage IS NOT NULL",
        ] {
            let mut st = c.prepare(sql)?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            for value in rows {
                let recorded = serde_json::from_str::<Value>(&value?).ok().map(|j| crate::gateway::Gateway::recorded_token_ids(&j)).unwrap_or_default();
                ids.extend(recorded);
            }
        }
        let mut st = c.prepare("SELECT gateway_token_id FROM session WHERE gateway_token_id IS NOT NULL")?;
        ids.extend(st.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?);
        ids.retain(|s| !s.trim().is_empty());
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    /// A project's tasks that are not closed, newest first (the agent's list).
    pub fn open_tasks_of(&self, project: &str, limit: usize) -> anyhow::Result<Vec<TaskRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {TASK_COLS} FROM task WHERE project = ?1 AND close_state IS NULL ORDER BY created_at DESC, id DESC LIMIT {}", limit.min(1000)))?;
        let rows = st.query_map([project], row_to_task)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Record a landed commit on one worktree entry (`worktrees[].commit` is filled at landing).
    pub fn set_worktree_commit(&self, id: &str, repo: &str, commit: &str) -> anyhow::Result<()> {
        self.set_worktree_field(id, repo, "commit", commit)
    }

    pub fn set_worktree_base(&self, id: &str, repo: &str, base: &str) -> anyhow::Result<()> {
        self.set_worktree_field(id, repo, "base_commit", base)
    }

    fn set_worktree_field(&self, id: &str, repo: &str, field: &str, value: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        let tx = c.unchecked_transaction()?;
        let mut wts = {
            let mut st = tx.prepare("SELECT worktrees FROM task WHERE id = ?1")?;
            let s: String = st.query_row([&id], |r| r.get(0))?;
            serde_json::from_str::<Value>(&s)?.as_array().cloned().unwrap_or_default()
        };
        let mut hit = false;
        for w in wts.iter_mut() {
            if w.get("repo").and_then(|v| v.as_str()) == Some(repo) {
                w[field] = Value::String(value.to_owned());
                hit = true;
            }
        }
        if !hit {
            bail!("task {id} has no worktree for repository {repo}");
        }
        tx.execute("UPDATE task SET worktrees = ?2, modified_at = ?3 WHERE id = ?1", params![id, j(Value::Array(wts)), now()])?;
        tx.commit()?;
        Ok(())
    }

    /// Replace the task's worktree entries (close records `kept_branch` and its tip here).
    pub fn set_worktrees(&self, id: &str, worktrees: &[Value]) -> anyhow::Result<()> {
        let c = self.write_conn();
        let n = c.execute("UPDATE task SET worktrees = ?2, modified_at = ?3 WHERE id = ?1", params![id, j(Value::Array(worktrees.to_vec())), now()])?;
        if n == 0 {
            bail!("task {id} not found");
        }
        Ok(())
    }

    pub fn assign_owner(&self, id: &str, owner: Option<&str>, record: &Value) -> anyhow::Result<i64> {
        let c = self.write_conn();
        let tx = c.unchecked_transaction()?;
        let n = tx.execute(
            "UPDATE task SET owner = ?2, modified_at = ?3 WHERE id = ?1",
            params![id, owner, now()],
        )?;
        if n == 0 {
            bail!("task {id} not found");
        }
        let line = record.get("line").and_then(Value::as_str).unwrap_or("");
        let prior: i64 = tx.query_row(
            "SELECT COUNT(*) FROM activity WHERE task_id = ?1 AND kind = 'owner' AND round IS NULL",
            params![id],
            |r| r.get(0),
        )?;
        tx.execute("INSERT INTO activity(task_id, kind, round, started_at, attempt) VALUES (?1, 'owner', NULL, ?2, ?3)", params![id, now(), prior + 1])?;
        let act = tx.last_insert_rowid();
        tx.execute(
            "UPDATE activity SET elapsed_s = 0.0, status = 'changed', reason = ?2, result = ?3 WHERE id = ?1",
            params![act, line, record.to_string()],
        )?;
        tx.commit()?;
        Ok(act)
    }

    /// Close the task. Idempotent: an already-closed task is left as it is and `false` is returned.
    pub fn close_task(&self, id: &str, close_state: &str, rounds: i64) -> anyhow::Result<bool> {
        let c = self.write_conn();
        let n = c.execute(
            "UPDATE task SET close_state = ?2, rounds = ?3, modified_at = ?4 WHERE id = ?1 AND close_state IS NULL",
            params![id, close_state, rounds, now()],
        )?;
        Ok(n > 0)
    }

    // ---- activity ----------------------------------------------------------

    /// Insert an activity row as it starts; returns its id so the row can be finished later.
    /// The attempt number is derived, never passed: one more than the rows this step
    /// (same task, kind and round) already has, so the first attempt of any step is 1.
    pub fn start_activity(&self, task_id: &str, kind: &str, round: Option<i64>) -> anyhow::Result<i64> {
        let c = self.write_conn();
        let prior: i64 = c.query_row(
            "SELECT COUNT(*) FROM activity WHERE task_id = ?1 AND kind = ?2 AND round IS ?3",
            params![task_id, kind, round],
            |r| r.get(0),
        )?;
        c.execute(
            "INSERT INTO activity(task_id, kind, round, started_at, attempt) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![task_id, kind, round, now(), prior + 1],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn record_decided_approval(&self, task_id: &str, round: Option<i64>, status: &str, record: &Value) -> anyhow::Result<i64> {
        let c = self.write_conn();
        let tx = c.unchecked_transaction()?;
        let prior: i64 = tx.query_row(
            "SELECT COUNT(*) FROM activity WHERE task_id = ?1 AND kind = 'approval' AND round IS ?2",
            params![task_id, round],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO activity(task_id, kind, round, started_at, elapsed_s, status, result, attempt) VALUES (?1, 'approval', ?2, ?3, 0.0, ?4, ?5, ?6)",
            params![task_id, round, now(), status, j(record.clone()), prior + 1],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// Open one row for this attempt of the land step (append-only: a retry adds a row,
    /// never rewrites the earlier one). `round` is the approval number: a fresh approval
    /// starts a new round. The attempt number still counts every land attempt for the task, so
    /// three approvals read attempts 1, 2, 3 while each approval has its own `task show` line.
    pub fn start_land_activity(&self, task_id: &str, round: Option<i64>) -> anyhow::Result<(i64, i64)> {
        let c = self.write_conn();
        let prior: i64 = c.query_row(
            "SELECT COUNT(*) FROM activity WHERE task_id = ?1 AND kind = 'land'",
            params![task_id],
            |r| r.get(0),
        )?;
        c.execute(
            "INSERT INTO activity(task_id, kind, round, started_at, attempt) VALUES (?1, 'land', ?2, ?3, ?4)",
            params![task_id, round, now(), prior + 1],
        )?;
        Ok((c.last_insert_rowid(), prior + 1))
    }

    /// Finish one land attempt on its own row: this attempt's elapsed time, status and
    /// refusal reason. Nothing from an earlier attempt is touched.
    pub fn finish_land_activity(&self, id: i64, elapsed_s: f64, status: &str, reason: Option<&str>) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute(
            "UPDATE activity SET elapsed_s = ?2, status = ?3, reason = ?4 WHERE id = ?1",
            params![id, elapsed_s, status, reason],
        )?;
        Ok(())
    }

    /// Set the person-readable reason on an activity row (a rebase conflict, a red check,
    /// a landing refusal) without changing its status.
    pub fn set_activity_reason(&self, id: i64, reason: Option<&str>) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE activity SET reason = ?2 WHERE id = ?1", params![id, reason])?;
        Ok(())
    }

    /// Finish an activity row with elapsed, status and (for model steps) tokens and turns.
    pub fn finish_activity(&self, id: i64, elapsed_s: f64, status: &str, tokens: Option<&Value>, turns: Option<i64>) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute(
            "UPDATE activity SET elapsed_s = ?2, status = ?3, tokens = ?4, turns = ?5 WHERE id = ?1",
            params![id, elapsed_s, status, tokens.map(|t| t.to_string()), turns],
        )?;
        Ok(())
    }

    /// Set tokens on an already-finished row (usage read from the gateway after the step).
    pub fn set_activity_tokens(&self, id: i64, tokens: &Value, turns: Option<i64>) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE activity SET tokens = ?2, turns = COALESCE(?3, turns) WHERE id = ?1", params![id, j(tokens.clone()), turns])?;
        Ok(())
    }

    /// Record what an activity concluded (its own evidence, not an argument it received).
    pub fn set_activity_result(&self, id: i64, result: &Value) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE activity SET result = ?2 WHERE id = ?1", params![id, j(result.clone())])?;
        Ok(())
    }

    /// Green verification rows of a task for the given tree, from the given workflow run,
    /// newest first. This is what `land` trusts instead of a receipt handed to it.
    pub fn green_verifications(&self, task_id: &str, tree: &str, run_id: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE task_id = ?1 AND kind LIKE 'verify:%' AND status = 'green' ORDER BY id DESC"))?;
        let rows = st.query_map([&task_id], row_to_activity)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().filter(|r| {
            r.result.as_ref().map(|v| v.get("tree").and_then(Value::as_str) == Some(tree) && v.get("run_id").and_then(Value::as_str) == Some(run_id) && v.pointer("/fingerprint").and_then(Value::as_str).is_some_and(|f| !f.is_empty())).unwrap_or(false)
        }).collect())
    }

    fn verification_rows_of_status(&self, task_id: &str, status: &str, tree: &str, run_id: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE task_id = ?1 AND kind LIKE 'verify:%' AND status = '{status}' ORDER BY id DESC"))?;
        let rows = st.query_map([&task_id], row_to_activity)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().filter(|r| {
            r.result.as_ref().map(|v| v.get("tree").and_then(Value::as_str) == Some(tree) && v.get("run_id").and_then(Value::as_str) == Some(run_id)).unwrap_or(false)
        }).collect())
    }

    pub fn not_run_verifications(&self, task_id: &str, tree: &str, run_id: &str) -> anyhow::Result<Vec<ActivityRow>> {
        Ok(self.verification_rows_of_status(task_id, crate::builtin::NOT_RUN, tree, run_id)?.into_iter().filter(|r| r.result.as_ref().and_then(|v| v.get("unknown")).and_then(Value::as_bool) == Some(true)).collect())
    }

    pub fn verification_rows(&self, task_id: &str, tree: &str, run_id: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE task_id = ?1 AND kind LIKE 'verify:%' AND status IS NOT NULL ORDER BY id DESC"))?;
        let rows = st.query_map([&task_id], row_to_activity)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().filter(|r| {
            r.result.as_ref().is_some_and(|v| {
                v.get("tree").and_then(Value::as_str) == Some(tree)
                    && v.get("run_id").and_then(Value::as_str) == Some(run_id)
                    && v.get("item").and_then(Value::as_str).is_some_and(|i| !i.is_empty())
            })
        }).collect())
    }

    /// Green verification rows of one item and one repository on a tree, from any task,
    /// newest first. A release cut reads this instead of running the gate again: the row's
    /// own `result.tree` names the tree it was evidence for, so a commit landed by another
    /// task (or a rebased one) has no row here until a gate has run on *its* tree.
    pub fn green_verifications_on_tree(&self, item: &str, repo: &str, tree: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let c = self.read_conn()?;
        // A database from before the `result` column existed (and the in-memory one
        // `open_read_only` hands back for a missing file) holds no receipt to read: no
        // record, not an error.
        let has_result: i64 = c.query_row("SELECT COUNT(*) FROM pragma_table_info('activity') WHERE name = 'result'", [], |r| r.get(0))?;
        if has_result == 0 {
            return Ok(Vec::new());
        }
        let kind = format!("verify:{item}");
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE kind = ?1 AND status = 'green' ORDER BY id DESC"))?;
        let rows = st.query_map([&kind], row_to_activity)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|r| {
                r.result.as_ref().is_some_and(|v| {
                    v.get("repo").and_then(Value::as_str) == Some(repo)
                        && v.get("tree").and_then(Value::as_str) == Some(tree)
                        && v.get("verdict").and_then(Value::as_str) == Some("green")
                })
            })
            .collect())
    }

    pub fn set_activity_status(&self, id: i64, status: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE activity SET status = ?2 WHERE id = ?1", params![id, status])?;
        Ok(())
    }

    pub fn activity(&self, id: i64) -> anyhow::Result<Option<ActivityRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE id = ?1"))?;
        let mut rows = st.query([&id])?;
        Ok(match rows.next()? { Some(r) => Some(row_to_activity(r)?), None => None })
    }

    pub fn activities_of(&self, task_id: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE task_id = ?1 ORDER BY id"))?;
        let rows = st.query_map([&task_id], row_to_activity)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// How many rows of a kind this task has. `land` uses the approval count as its round,
    /// so every fresh approval is its own `task show` line.
    pub fn activity_count_of_kind(&self, task_id: &str, kind: &str) -> anyhow::Result<i64> {
        let c = self.read_conn()?;
        Ok(c.query_row(
            "SELECT COUNT(*) FROM activity WHERE task_id = ?1 AND kind = ?2",
            params![task_id, kind],
            |r| r.get(0),
        )?)
    }

    /// The most recent activity of a kind for a task (e.g. the `agent` row, for history).
    pub fn last_activity_of_kind(&self, task_id: &str, kind: &str) -> anyhow::Result<Option<ActivityRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE task_id = ?1 AND kind = ?2 ORDER BY id DESC LIMIT 1"))?;
        let mut rows = st.query([&task_id, &kind])?;
        Ok(match rows.next()? { Some(r) => Some(row_to_activity(r)?), None => None })
    }

    /// The most recent row of one round of a step (the attempt of `agent` round 2 that was
    /// running when the control plane went away, say).
    pub fn last_activity_of_round(&self, task_id: &str, kind: &str, round: i64) -> anyhow::Result<Option<ActivityRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE task_id = ?1 AND kind = ?2 AND round = ?3 ORDER BY id DESC LIMIT 1"))?;
        let mut rows = st.query(params![task_id, kind, round])?;
        Ok(match rows.next()? { Some(r) => Some(row_to_activity(r)?), None => None })
    }

    /// Every round row (`agent` or `review`) that started no later than `before` (the serve's
    /// own start, to the second) and never ended: a round that was running when the previous
    /// serve process went away. The harness never outlives its process, and the caller runs
    /// before this process's worker exists, so every one of these was interrupted. Timestamps
    /// have second resolution: a leftover killed and restarted within one second must not
    /// share its second with the new start and slip through, hence `<=`.
    pub fn open_rounds_before(&self, before: &str) -> anyhow::Result<Vec<ActivityRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE kind IN ('agent','review') AND status IS NULL AND started_at <= ?1 AND task_id IN (SELECT id FROM task WHERE close_state IS NULL) ORDER BY id"))?;
        let rows = st.query_map([&before], row_to_activity)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// A round was interrupted by infrastructure: say so on the round's own row (what a
    /// person reads on the step) and step the task's counter, once. The row's result records
    /// `interrupted` with its class, and `counted` once the counter was stepped for it, so a
    /// retried activity or a reconcile that got to the row first never counts a round twice.
    /// Returns the counter after this interruption (it stops at `limit`) and whether this
    /// call was the one that counted it.
    pub fn mark_round_interrupted(&self, task: &str, kind: &str, round: i64, reason: &str, cause: &str, limit: i64, count_it: bool, by: &str) -> anyhow::Result<(i64, bool)> {
        let c = self.write_conn();
        let tx = c.unchecked_transaction()?;
        let row = {
            let mut st = tx.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE task_id = ?1 AND kind = ?2 AND round = ?3 ORDER BY id DESC LIMIT 1"))?;
            let mut rows = st.query_map(params![task, kind, round], row_to_activity)?;
            match rows.next() {
                Some(Ok(r)) => Some(r),
                Some(Err(e)) => return Err(e.into()),
                None => None,
            }
        };
        // A round this call already counted is left exactly as it was: a retry of the activity
        // changes neither the row nor the counter. A round that never opened a row (the
        // activity failed before its first write) has nothing to mark and is counted all the
        // same, so the allowance still bounds it.
        let already_counted = row.as_ref().is_some_and(|row| row.result.as_ref().and_then(|r| r.get("counted")).and_then(Value::as_bool) == Some(true));
        let counts = count_it && !already_counted;
        // A row that already says it was interrupted (the serve start found it) keeps its words:
        // "the control plane restarted while the round ran" is the more precise reason a
        // person reads on the step. The workflow's recording of the same round adds `counted`
        // and changes nothing else on the row.
        let said = row.as_ref().is_some_and(|row| row.result.as_ref().and_then(|r| r.get("interrupted")).and_then(Value::as_bool) == Some(true));
        if let (Some(row), true) = (row.as_ref(), !(count_it && already_counted)) {
            let mut result = row.result.clone().filter(|v| v.is_object()).unwrap_or_else(|| serde_json::json!({}));
            result["interrupted"] = serde_json::json!(true);
            result["cause"] = serde_json::json!(cause);
            if count_it {
                result["counted"] = serde_json::json!(true);
            }
            if let Some(o) = result.as_object_mut() {
                o.entry("interrupted_by").or_insert_with(|| serde_json::json!(by));
            }
            let elapsed = row.elapsed_s.or_else(|| {
                chrono::DateTime::parse_from_rfc3339(&row.started_at).ok().map(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds() as f64)
            }).unwrap_or(0.0);
            if row.status.is_none() {
                tx.execute("UPDATE activity SET elapsed_s = ?2, status = 'error', reason = ?3, result = ?4 WHERE id = ?1", params![row.id, elapsed, reason, j(result.clone())])?;
            } else if said {
                tx.execute("UPDATE activity SET result = ?2 WHERE id = ?1", params![row.id, j(result.clone())])?;
            } else {
                tx.execute("UPDATE activity SET reason = ?2, result = ?3 WHERE id = ?1", params![row.id, reason, j(result.clone())])?;
            }
        }
        // The counter steps once per counted round and stops at the limit.
        if counts {
            tx.execute("UPDATE task SET interrupts = MIN(interrupts + 1, ?2), modified_at = ?3 WHERE id = ?1", params![task, limit, now()])?;
        }
        let count = count_interrupts(&tx, task)?;
        tx.commit()?;
        Ok((count, counts))
    }

    /// Was an activity of this kind already finished with this status for this task?
    /// Used by the close step to be idempotent per task.
    pub fn activity_with_status_exists(&self, task_id: &str, kind: &str, status: &str) -> anyhow::Result<bool> {
        let c = self.read_conn()?;
        let n: Option<i64> = c
            .query_row(
                "SELECT COUNT(*) FROM activity WHERE task_id = ?1 AND kind = ?2 AND status = ?3",
                params![task_id, kind, status],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(n.unwrap_or(0) > 0)
    }

    /// The largest activity id in the store: a new event subscription starts after it, so it
    /// never fires for an event that happened before it existed.
    pub fn max_activity_id(&self) -> anyhow::Result<i64> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT COALESCE(MAX(id), 0) FROM activity", [], |r| r.get(0))?)
    }

    /// Activity rows of one project newer than `since`, with the task's owner. The event
    /// source reads this table (not an in-memory log): a restart can tell what happened while
    /// it was down and record it as missed instead of firing.
    pub fn task_events_after(&self, project: &str, since: i64, owned_by: Option<&str>) -> anyhow::Result<Vec<TaskEventRow>> {
        let c = self.read_conn()?;
        let sql = match owned_by {
            Some(_) => "SELECT a.id, a.task_id, a.kind, a.status, t.owner FROM activity a JOIN task t ON t.id = a.task_id WHERE a.id > ?1 AND t.project = ?2 AND t.owner = ?3 ORDER BY a.id",
            None => "SELECT a.id, a.task_id, a.kind, a.status, t.owner FROM activity a JOIN task t ON t.id = a.task_id WHERE a.id > ?1 AND t.project = ?2 ORDER BY a.id",
        };
        let mut st = c.prepare(sql)?;
        let map = |r: &rusqlite::Row| Ok(TaskEventRow { id: r.get(0)?, task_id: r.get(1)?, kind: r.get(2)?, status: r.get(3)?, owner: r.get(4)? });
        let rows = match owned_by {
            Some(bot) => st.query_map(params![since, project, bot], map)?.collect::<Result<Vec<_>, _>>()?,
            None => st.query_map(params![since, project], map)?.collect::<Result<Vec<_>, _>>()?,
        };
        Ok(rows)
    }

    /// The named activity rows of one project, with their task's owner: the rows a
    /// subscription read while they were still running. An activity row is inserted when its
    /// step starts and finished in place (`start_activity`/`finish_activity`,
    /// `start_land_activity`/`finish_land_activity`), so a verification turning red or a
    /// landing completing happens to a row that already exists.
    pub fn task_events_by_ids(&self, ids: &[i64], project: &str, owned_by: Option<&str>) -> anyhow::Result<Vec<TaskEventRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let c = self.read_conn()?;
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let sql = match owned_by {
            Some(_) => format!("SELECT a.id, a.task_id, a.kind, a.status, t.owner FROM activity a JOIN task t ON t.id = a.task_id WHERE a.id IN ({list}) AND t.project = ?1 AND t.owner = ?2 ORDER BY a.id"),
            None => format!("SELECT a.id, a.task_id, a.kind, a.status, t.owner FROM activity a JOIN task t ON t.id = a.task_id WHERE a.id IN ({list}) AND t.project = ?1 ORDER BY a.id"),
        };
        let mut st = c.prepare(&sql)?;
        let map = |r: &rusqlite::Row| Ok(TaskEventRow { id: r.get(0)?, task_id: r.get(1)?, kind: r.get(2)?, status: r.get(3)?, owner: r.get(4)? });
        let rows = match owned_by {
            Some(bot) => st.query_map(params![project, bot], map)?.collect::<Result<Vec<_>, _>>()?,
            None => st.query_map(params![project], map)?.collect::<Result<Vec<_>, _>>()?,
        };
        Ok(rows)
    }

    /// The bot's token spend on one local day.
    pub fn bot_day_tokens(&self, session_id: &str, day: &str) -> anyhow::Result<u64> {
        let c = self.read_conn()?;
        let n: i64 = c.query_row("SELECT COALESCE(tokens, 0) FROM bot_day WHERE session_id = ?1 AND day = ?2", params![session_id, day], |r| r.get(0)).optional()?.unwrap_or(0);
        Ok(n.max(0) as u64)
    }

    pub fn add_bot_day_tokens(&self, session_id: &str, day: &str, tokens: u64) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute(
            "INSERT INTO bot_day(session_id, day, tokens) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id, day) DO UPDATE SET tokens = tokens + excluded.tokens",
            params![session_id, day, tokens as i64],
        )?;
        Ok(())
    }

    /// A bot's one-line goal. `None` clears it: the column is nullable and a bot may start,
    /// and live, without one (261205-1EkY).
    pub fn set_bot_goal(&self, session_id: &str, goal: Option<&str>) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("UPDATE session SET bot_goal = ?2, bot_goal_at = ?3 WHERE id = ?1", params![session_id, goal, now()])?;
        Ok(())
    }

    pub fn scheduler_meta(&self, key: &str) -> anyhow::Result<Option<String>> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT value FROM scheduler_meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_scheduler_meta(&self, key: &str, value: Option<&str>) -> anyhow::Result<()> {
        let c = self.write_conn();
        match value {
            Some(v) => { c.execute("INSERT INTO scheduler_meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, v])?; }
            None => { c.execute("DELETE FROM scheduler_meta WHERE key = ?1", [key])?; }
        }
        Ok(())
    }

    pub fn scheduler_meta_from(&self, prefix: &str) -> anyhow::Result<Vec<(String, String)>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT key, value FROM scheduler_meta WHERE key >= ?1 AND key < ?2 ORDER BY key")?;
        let end = format!("{prefix}{}", char::MAX);
        let rows = st.query_map(params![prefix, end], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn setting(&self, key: &str) -> anyhow::Result<Option<String>> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT value FROM setting WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        c.execute("INSERT INTO setting(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
        Ok(())
    }

    pub fn running_tasks_of(&self, project: &str, bot: &str) -> anyhow::Result<i64> {
        let c = self.read_conn()?;
        Ok(running_tasks_at(&c, project, bot, "")?)
    }

    pub fn work_in_flight(&self, project: &str) -> bool {
        let Ok(c) = self.read_conn() else { return true };
        c.query_row(
            "SELECT EXISTS(SELECT 1 FROM activity a JOIN task t ON t.id = a.task_id WHERE t.project = ?1 AND t.close_state IS NULL AND a.status IS NULL AND a.kind NOT IN ('slot', 'approval'))",
            params![project],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n != 0)
        .unwrap_or(true)
    }

    pub fn round_slot(&self, task: &str, project: &str, owner: &str, max: i64, round: i64) -> anyhow::Result<crate::types::RoundSlotOut> {
        let c = self.write_conn();
        round_slot_at(&c, task, project, owner, max, round)
    }

    pub fn hand_over_round_slot(&self, task: &str, project: &str, owner: &str, max: i64) -> anyhow::Result<Option<crate::types::RoundSlotOut>> {
        let c = self.write_conn();
        let round: Option<i64> = c
            .query_row(
                "SELECT COALESCE(round, 0) FROM activity WHERE task_id = ?1 AND kind IN ('agent', 'review') AND status IS NULL ORDER BY id DESC LIMIT 1",
                [task],
                |r| r.get(0),
            )
            .optional()?;
        let Some(round) = round else { return Ok(None) };
        Ok(Some(round_slot_at(&c, task, project, owner, max, round)?))
    }

    pub fn start_round_slot(&self, task: &str, round: i64) -> anyhow::Result<crate::types::RoundSlotOut> {
        let c = self.write_conn();
        close_slot_rows(&c, task, "released")?;
        start_slot_row(&c, task, round, 0, 0)?;
        Ok(crate::types::RoundSlotOut { started: true, waited: false, running: 0, max: 0, reason: String::new(), place: 0, since: None })
    }

    pub fn open_slot_reason(&self, task: &str) -> anyhow::Result<Option<String>> {
        let c = self.read_conn()?;
        let row: Option<(Option<String>, String)> = c
            .query_row(
                "SELECT reason, started_at FROM activity WHERE task_id = ?1 AND kind = 'slot' AND status IS NULL ORDER BY id DESC LIMIT 1",
                [task],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.map(|(reason, since)| reason.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| format!("queued since {since}"))))
    }

    pub fn close_round_slots(&self, task: &str, status: &str) -> anyhow::Result<()> {
        let c = self.write_conn();
        close_slot_rows(&c, task, status)?;
        Ok(())
    }

    pub fn open_waits_of(&self, project: &str, bot: &str) -> anyhow::Result<Vec<TaskEventRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT a.id, a.task_id, a.kind, a.status, t.owner FROM activity a JOIN task t ON t.id = a.task_id WHERE t.project = ?1 AND t.owner = ?2 AND t.close_state IS NULL AND t.workflow <> ?3 AND a.kind = 'approval' AND a.status IS NULL ORDER BY a.id")?;
        let map = |r: &rusqlite::Row| Ok(TaskEventRow { id: r.get(0)?, task_id: r.get(1)?, kind: r.get(2)?, status: r.get(3)?, owner: r.get(4)? });
        Ok(st.query_map(params![project, bot, crate::types::MERGE_WORKFLOW_NAME], map)?.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn owner_waits(&self) -> anyhow::Result<Vec<OwnedWaitRow>> {
        let c = self.read_conn()?;
        let mut st = c.prepare("SELECT a.id, a.task_id, t.project, t.owner, t.workflow FROM activity a JOIN task t ON t.id = a.task_id WHERE t.close_state IS NULL AND t.owner IS NOT NULL AND a.kind = 'approval' AND a.status IS NULL ORDER BY a.id")?;
        let map = |r: &rusqlite::Row| Ok(OwnedWaitRow { id: r.get(0)?, task_id: r.get(1)?, project: r.get(2)?, owner: r.get(3)?, workflow: r.get(4)? });
        Ok(st.query_map([], map)?.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn activity_id_range(&self) -> anyhow::Result<(i64, i64)> {
        let c = self.read_conn()?;
        Ok(c.query_row("SELECT COALESCE(MIN(id), 0), COALESCE(MAX(id), 0) FROM activity", [], |r| Ok((r.get(0)?, r.get(1)?)))?)
    }

    pub fn activities_of_tasks(&self, task_ids: &[String]) -> anyhow::Result<HashMap<String, Vec<ActivityRow>>> {
        let mut out: HashMap<String, Vec<ActivityRow>> = HashMap::new();
        if task_ids.is_empty() {
            return Ok(out);
        }
        let c = self.read_conn()?;
        let ids = serde_json::to_string(task_ids)?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE task_id IN (SELECT value FROM json_each(?1)) ORDER BY task_id, id"))?;
        let rows = st.query_map([&ids], row_to_activity)?;
        for row in rows {
            let row = row?;
            out.entry(row.task_id.clone()).or_default().push(row);
        }
        Ok(out)
    }

    pub fn activities_of_tasks_with(&self, task_ids: &[String], kind: &str, status: &str) -> anyhow::Result<HashMap<String, Vec<ActivityRow>>> {
        let mut out: HashMap<String, Vec<ActivityRow>> = HashMap::new();
        if task_ids.is_empty() {
            return Ok(out);
        }
        let c = self.read_conn()?;
        let ids = serde_json::to_string(task_ids)?;
        let mut st = c.prepare(&format!("SELECT {ACT_COLS} FROM activity WHERE kind = ?2 AND status = ?3 AND task_id IN (SELECT value FROM json_each(?1)) ORDER BY task_id, id"))?;
        let rows = st.query_map(params![ids, kind, status], row_to_activity)?;
        for row in rows {
            let row = row?;
            out.entry(row.task_id.clone()).or_default().push(row);
        }
        Ok(out)
    }
}


#[cfg(test)]
mod tests;
