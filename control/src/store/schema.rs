pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS project (
    id              TEXT PRIMARY KEY,
    workspace       TEXT NOT NULL,
    created_at      TEXT NOT NULL,
    last_opened_at  TEXT,
    -- The tracked declaration files as the control plane last admitted them. A declaration
    -- that still reads the same was written before checks had to describe themselves and
    -- keeps working; one that changed since must describe every check of its own.
    declaration     TEXT
);
CREATE TABLE IF NOT EXISTS task (
    id              TEXT PRIMARY KEY,
    project         TEXT NOT NULL,
    created_by      TEXT NOT NULL,
    -- The bot name a task belongs to, or NULL for a person's task (261204-xLfa).
    owner           TEXT,
    created_at      TEXT NOT NULL,
    tags            TEXT NOT NULL,
    title           TEXT NOT NULL,
    desc            TEXT NOT NULL,
    spec_files      TEXT NOT NULL,
    model_overrides TEXT NOT NULL,
    workflow        TEXT NOT NULL,
    workflow_id     TEXT,
    worktrees       TEXT NOT NULL,
    rounds          INTEGER NOT NULL DEFAULT 0,
    close_state     TEXT,
    modified_at     TEXT NOT NULL,
    -- How many times a round of this task was interrupted by infrastructure (the control
    -- plane restarted, the connection to the model broke); it stops at the workflow's limit.
    interrupts      INTEGER NOT NULL DEFAULT 0,
    bases           TEXT
);
CREATE TABLE IF NOT EXISTS activity (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id     TEXT NOT NULL,
    kind        TEXT NOT NULL,
    round       INTEGER,
    started_at  TEXT NOT NULL,
    elapsed_s   REAL,
    tokens      TEXT,
    turns       INTEGER,
    status      TEXT,
    attempts    INTEGER,
    reason      TEXT,
    attempt     INTEGER,
    priority    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS activity_task ON activity(task_id, id);
CREATE TABLE IF NOT EXISTS task_note (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id     TEXT NOT NULL,
    actor       TEXT NOT NULL,
    at          TEXT NOT NULL,
    text        TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS task_note_task ON task_note(task_id, id);
CREATE INDEX IF NOT EXISTS task_project ON task(project, created_at);

-- Sessions (12-sessions): product state, NOT ledger facts. A session is a plain chat with a
-- role in the project's main checkouts; nothing of it goes into `activity`.
CREATE TABLE IF NOT EXISTS session (
    id                TEXT PRIMARY KEY,
    project           TEXT NOT NULL,
    role              TEXT NOT NULL,
    title             TEXT NOT NULL,
    model             TEXT NOT NULL,
    -- The thinking level its next turn runs at (off | minimal | low | medium | high | xhigh | max).
    thinking          TEXT NOT NULL DEFAULT 'medium',
    -- The permission its next turn runs under (read-only | workspace-write | full-access).
    permission        TEXT NOT NULL DEFAULT 'workspace-write',
    created_at        TEXT NOT NULL,
    ended_at          TEXT,
    agent_session     TEXT,
    gateway_token_id  TEXT,
    api_token_hash    TEXT,
    -- chat | task | review | agent | bot (the transcript's kind), and its file under the data dir.
    kind              TEXT NOT NULL DEFAULT 'chat',
    path              TEXT,
    -- A bot session's name (unique per project) and its one-line goal (261204-xLfa).
    bot_name          TEXT,
    bot_goal          TEXT,
    -- The history policy: the token window its turns give the model, and how much must
    -- fall out of it before the summary is rewritten. Null: the defaults (150k, 50k).
    history_window    INTEGER,
    history_refresh   INTEGER,
    ended_reason      TEXT,
    reopened_as       TEXT,
    handover          TEXT,
    bot_goal_at       TEXT
);
CREATE TABLE IF NOT EXISTS session_message (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id  TEXT NOT NULL,
    at          TEXT NOT NULL,
    role        TEXT NOT NULL,
    text        TEXT NOT NULL,
    source      TEXT,
    model       TEXT,
    status      TEXT,
    usage       TEXT,
    turns       INTEGER,
    context     TEXT,
    attachments TEXT,
    history_cap INTEGER,
    history_dropped INTEGER
);
CREATE TABLE IF NOT EXISTS session_attachment (
    id          TEXT PRIMARY KEY,
    session_id  TEXT NOT NULL,
    name        TEXT NOT NULL,
    media_type  TEXT NOT NULL,
    bytes       INTEGER NOT NULL,
    created_at  TEXT NOT NULL,
    from_side   TEXT NOT NULL DEFAULT 'person',
    note        TEXT,
    source      TEXT
);
CREATE INDEX IF NOT EXISTS session_attachment_session ON session_attachment(session_id, created_at, id);
CREATE INDEX IF NOT EXISTS session_message_session ON session_message(session_id, id);
CREATE INDEX IF NOT EXISTS session_project ON session(project, created_at);

-- Subscriptions (261204-P9w9): a session can be woken by time or by a task event. A row is
-- the whole schedule: there is no cron file and no process between rounds. `source` and
-- `condition` are JSON; the scheduler derives `next_due_at` and the event watermark.
-- `open_event_ids` is a JSON array of the activity rows the subscription read while they were
-- still running and must look at again: an activity row is inserted when its step starts and
-- finished in place, so a completion is a change to a row, not a new one.
CREATE TABLE IF NOT EXISTS subscription (
    id            TEXT PRIMARY KEY,
    session_id    TEXT NOT NULL,
    source        TEXT NOT NULL,
    condition     TEXT NOT NULL,
    prompt        TEXT NOT NULL,
    created_by    TEXT NOT NULL,
    created_at    TEXT NOT NULL,
    expires_at    TEXT,
    once          INTEGER NOT NULL DEFAULT 0,
    active        INTEGER NOT NULL DEFAULT 1,
    next_due_at   TEXT,
    last_event_id INTEGER NOT NULL DEFAULT 0,
    open_event_ids TEXT NOT NULL DEFAULT '',
    coalesced     INTEGER NOT NULL DEFAULT 0,
    coalesced_text TEXT,
    state         TEXT NOT NULL DEFAULT 'active',
    last_fired_at TEXT,
    looked_at     TEXT
);
CREATE INDEX IF NOT EXISTS subscription_session ON subscription(session_id, active);
CREATE INDEX IF NOT EXISTS subscription_active ON subscription(active, next_due_at);

-- What a subscription did: fired, fired late, coalesced, missed, expired, closed, budget-spent,
-- concurrency-wait. Product state, kept for the person and for tests; never a ledger fact.
CREATE TABLE IF NOT EXISTS subscription_log (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    subscription_id TEXT,
    session_id      TEXT NOT NULL,
    at              TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    detail          TEXT
);
CREATE INDEX IF NOT EXISTS subscription_log_session ON subscription_log(session_id, id);

-- A bot's token spend for one local day, and whether the one "budget spent" line was written.
CREATE TABLE IF NOT EXISTS bot_day (
    session_id      TEXT NOT NULL,
    day             TEXT NOT NULL,
    tokens          INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session_id, day)
);

-- Small scheduler state: the concurrency notice a bot has already been given, say.
CREATE TABLE IF NOT EXISTS scheduler_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS setting (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS pr_tracks (
    owner_kind          TEXT NOT NULL,
    owner_id            TEXT NOT NULL,
    repo                TEXT NOT NULL,
    branch              TEXT NOT NULL DEFAULT '',
    jira                TEXT,
    pr_number           INTEGER NOT NULL DEFAULT 0,
    url                 TEXT NOT NULL DEFAULT '',
    base_branch         TEXT NOT NULL DEFAULT '',
    last_head_sha       TEXT NOT NULL DEFAULT '',
    last_state          TEXT NOT NULL DEFAULT 'OPEN',
    own_comment_ids     TEXT NOT NULL DEFAULT '[]',
    handled_review_ids  TEXT NOT NULL DEFAULT '[]',
    auto_rounds         INTEGER NOT NULL DEFAULT 0,
    last_notified_key   TEXT NOT NULL DEFAULT '',
    updated_at          TEXT NOT NULL,
    title               TEXT NOT NULL DEFAULT '',
    base_body           TEXT NOT NULL DEFAULT '',
    body_linked         INTEGER NOT NULL DEFAULT 0,
    merge_commit        TEXT NOT NULL DEFAULT '',
    ci_state            TEXT NOT NULL DEFAULT '',
    review_state        TEXT NOT NULL DEFAULT '',
    merge_state         TEXT NOT NULL DEFAULT '',
    last_event_key      TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (owner_kind, owner_id, repo)
);
"#;
