//! Background jobs: a bash command that outlives its tool call.
//!
//! A tool call that may run longer than [`INLINE_WAIT_S`] never holds the model. The bash
//! tool waits that long for its command; past it the command is a job: it keeps running in
//! its own process group under the same sandbox, its output is appended to a file under the
//! session's (or round's) state directory, and the tool returns "job 7 started · still
//! running · N lines so far" with the first lines of output. A watcher waits on the process;
//! when it exits the runner hands "job 7 finished · exit 0 · last 40 lines: …" to the agent
//! loop through the steering queue, which delivers it at the next step boundary — the same
//! path a person's steered message uses. A turn does not end while one of its jobs still
//! runs: when the model stops with a job outstanding the runner waits for the next exit and
//! continues the loop with it ([`crate::turn`], [`crate::task_agent`], [`crate::reviewer`]).
//!
//! The job table (`<control dir>/jobs/table.json`: id, pid, command, started_at, output file,
//! status) lives with the turn's other control files, which its commands cannot write (the
//! table names processes the control plane may stop), so it survives a control-plane restart:
//! a job whose pid is gone at the next start is marked finished and its output is queued for
//! the session's next turn; one still running is watched until it ends ([`recover_jobs`]).
//!
//! `job_status <id>` answers at once (running for 37 s, 120 lines, the last 10) and
//! `job_wait <id>` waits up to 10 s then answers. Both are read-only and every permission
//! gets them. A job's own timeout (10 minutes for a session, 30 for a task round) kills its
//! process group and its exit is delivered as a timeout; when its turn ends every job it
//! started is stopped ([`Jobs::stop_all`]), and a task's close stops what its rounds left
//! through the process sweep, which reads the tables under the task's directories
//! ([`stop_jobs_under`]).
#![allow(unreachable_pub)]
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rpi_agent::{AgentError, AgentTool, AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_ai::types::{Schema, Tool};
use rpi_harness::agent_harness::AgentLane as _;
use rpi_tools::truncate::trim_to_last_utf8_bytes;
use rpi_tools::{DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES, TruncationLimit, TruncationOptions, TruncationResult, truncate_tail};
use rpi_tools::output_decode::StreamDecoder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::sweep::TurnSweep;
use crate::transcript::now_ms;

/// How long a bash call waits for its command before the command becomes a job.
pub const INLINE_WAIT_S: u64 = 10;
/// A session job's own timeout: its process group is killed and its exit is delivered as
/// a timeout.
pub const SESSION_JOB_TIMEOUT_S: u64 = 10 * 60;
/// A task round's job timeout (a developer or review round).
pub const ROUND_JOB_TIMEOUT_S: u64 = 30 * 60;
/// Lines of output an exit message carries.
pub const EXIT_LINES: usize = 40;
/// Lines of output `job_status` and `job_wait` show.
pub const STATUS_LINES: usize = 10;
/// Lines of output the job line carries.
pub const START_LINES: usize = 5;
/// How long `job_wait` waits for a job before it answers.
pub const JOB_WAIT_S: u64 = 120;
/// The tail of a job's output kept in memory (the bound rpi's capture keeps).
const MAX_TAIL_BYTES: usize = DEFAULT_MAX_BYTES * 2;
/// The most one read of an output file takes; the rest is read by the next one.
const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;
/// The most a finished job's output file keeps: a command that printed for its whole
/// timeout must not fill the disk under a run directory (kept a week). The model only ever
/// reads the tail; the file keeps its last [`MAX_OUTPUT_FILE_BYTES`].
pub const MAX_OUTPUT_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// The file the job table lives in, under `<state dir>/jobs`.
pub const TABLE_FILE: &str = "table.json";

/// How long a call waits and how long a job may run, for one turn or round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobSettings {
    /// How long a bash call waits for its command before it becomes a job.
    pub wait_s: u64,
    /// A job's own timeout in seconds.
    pub timeout_s: u64,
}

impl Default for JobSettings {
    /// A session's: a 10 s wait, a 10 minute job.
    fn default() -> Self {
        Self { wait_s: INLINE_WAIT_S, timeout_s: SESSION_JOB_TIMEOUT_S }
    }
}

impl JobSettings {
    /// A task round's: the same wait, and the round's declared bash timeout as the job
    /// timeout (30 minutes when it declares none).
    pub fn for_round(timeout_s: Option<u64>) -> Self {
        Self { wait_s: INLINE_WAIT_S, timeout_s: timeout_s.unwrap_or(ROUND_JOB_TIMEOUT_S).max(1) }
    }
}

/// One row of the job table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: u64,
    /// The process group's leader: the shell that runs the command.
    pub pid: u32,
    pub command: String,
    pub started_ms: i64,
    /// The file the command's output is appended to.
    pub output: PathBuf,
    /// running | finished | timed_out | stopped
    #[serde(default = "running_status")]
    pub status: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub finished_ms: Option<i64>,
    /// Why a job stopped or timed out, in words.
    #[serde(default)]
    pub reason: Option<String>,
    /// The chat turn or task/review round that started it.
    #[serde(default)]
    pub turn: String,
}

fn running_status() -> String {
    "running".into()
}

impl JobRecord {
    pub fn is_running(&self) -> bool {
        self.status == "running"
    }

    /// `job 7`: the row's name in the chat and in every sentence about it.
    pub fn name(&self) -> String {
        format!("job {}", self.id)
    }

    /// How long the job has run (or did run), in seconds.
    pub fn elapsed_s(&self, now: i64) -> u64 {
        (self.finished_ms.unwrap_or(now) - self.started_ms).max(0) as u64 / 1000
    }

    /// Its state in words: `running for 37 s`, `finished · exit 0`, `timed out after 600 s`,
    /// `stopped · the turn ended`.
    pub fn state(&self, now: i64) -> String {
        match self.status.as_str() {
            "running" => format!("running for {} s", self.elapsed_s(now)),
            "timed_out" => self.reason.clone().unwrap_or_else(|| "timed out".to_owned()),
            "stopped" => match &self.reason {
                Some(reason) => format!("stopped · {reason}"),
                None => "stopped".to_owned(),
            },
            _ => match self.exit_code {
                Some(code) => format!("finished · exit {code}"),
                None => format!("finished · exit unknown"),
            },
        }
    }

    /// The first part of the exit sentence: `job 7 finished · exit 0`.
    pub fn exit_headline(&self, now: i64) -> String {
        format!("{} {}", self.name(), self.state(now))
    }
}

pub fn table_path(dir: &Path) -> PathBuf {
    dir.join(TABLE_FILE)
}

/// The job table of one directory, oldest first. A missing or unreadable table is empty.
pub fn read_table(dir: &Path) -> Vec<JobRecord> {
    let Ok(text) = fs::read_to_string(table_path(dir)) else { return Vec::new() };
    let Ok(value) = serde_json::from_str::<Value>(&text) else { return Vec::new() };
    let list = value.get("jobs").and_then(Value::as_array).cloned().unwrap_or_else(|| match value {
        Value::Array(list) => list,
        _ => Vec::new(),
    });
    list.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect()
}

/// Write the table atomically: a new file, then the rename.
pub fn write_table(dir: &Path, records: &[JobRecord]) {
    let _ = fs::create_dir_all(dir);
    let path = table_path(dir);
    let tmp = dir.join(format!("{TABLE_FILE}.{}.tmp", std::process::id()));
    if fs::write(&tmp, json!({ "jobs": records }).to_string()).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

/// SIGKILL a job's process group (the shell and everything it started). Whether a signal was
/// delivered: a sandbox that allows signals only to self refuses it, and the command then
/// runs to its own end.
pub fn kill_group(pid: u32) -> bool {
    unsafe {
        if libc::kill(-(pid as libc::pid_t), libc::SIGKILL) == 0 {
            return true;
        }
        libc::kill(pid as libc::pid_t, libc::SIGKILL) == 0
    }
}

/// Whether the process `pid` still is this job's. A row names its process by pid alone, and
/// a pid is reused: between a control plane's death and its restart the job's process may be
/// gone and another process may carry its number, so a row is only acted on (watched, or
/// killed by the sweep) when the process's command line still names the job's command. Where
/// the command line cannot be read at all (a sandboxed control plane, no `ps`), the pid is
/// taken for the job's: the sweep must not go blind there.
pub fn pid_is_job(pid: u32, command: &str) -> bool {
    let head: String = command.lines().next().unwrap_or("").trim().chars().take(80).collect();
    if head.is_empty() {
        return true;
    }
    let Some(line) = command_line(pid) else { return true };
    line.contains(&head)
}

/// A process's command line as `ps` prints it (`None` when `ps` cannot answer).
fn command_line(pid: u32) -> Option<String> {
    let out = std::process::Command::new("ps").args(["-ww", "-o", "command=", "-p", &pid.to_string()]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Stop a process and say whether it is gone: SIGKILL to its group, then up to `grace` for
/// it to leave the process table.
pub fn kill_and_wait(pid: u32, grace: Duration) -> bool {
    if !crate::procs::alive(pid) {
        return true;
    }
    kill_group(pid);
    let started = Instant::now();
    while crate::procs::alive(pid) {
        if started.elapsed() > grace {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// What has been read of a job's output so far. New bytes are read from `offset` each time,
/// so the line count is exact and nothing is read twice.
#[derive(Default)]
pub struct OutputState {
    offset: u64,
    completed_lines: usize,
    current_line_bytes: usize,
    last_completed_line_bytes: usize,
    total_bytes: usize,
    tail: String,
    decoder: StreamDecoder,
}

impl OutputState {
    /// Read what the file gained since the last read, at most [`MAX_READ_BYTES`].
    pub fn poll(&mut self, path: &Path) {
        let Ok(mut file) = File::open(path) else { return };
        let len = match file.metadata() {
            Ok(m) => m.len(),
            Err(_) => return,
        };
        if len <= self.offset {
            return;
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut bytes = Vec::new();
        let take = (len - self.offset).min(MAX_READ_BYTES) as usize;
        if file.take(take as u64).read_to_end(&mut bytes).is_err() {
            return;
        }
        self.offset += bytes.len() as u64;
        let text = self.decoder.push(&bytes);
        self.ingest(&sanitize_and_strip_cr(&text));
    }

    /// Read to the end of the file.
    pub fn drain(&mut self, path: &Path) {
        for _ in 0..4096 {
            let before = self.offset;
            self.poll(path);
            if self.offset == before {
                break;
            }
        }
    }

    /// The process ended: whatever the decoder held back is the end of the output.
    pub fn close(&mut self) {
        let rest = self.decoder.finish();
        self.ingest(&sanitize_and_strip_cr(&rest));
    }

    fn ingest(&mut self, text: &str) {
        // Counted on the sanitized text, as rpi's capture does.
        self.total_bytes += text.len();
        self.completed_lines += text.matches('\n').count();
        if let Some((complete, tail)) = text.rsplit_once('\n') {
            self.last_completed_line_bytes = complete.rsplit_once('\n').map_or(self.current_line_bytes + complete.len(), |(_, line)| line.len());
            self.current_line_bytes = tail.len();
        } else {
            self.current_line_bytes += text.len();
        }
        self.tail.push_str(text);
        if self.tail.len() > MAX_TAIL_BYTES {
            let keep = trim_to_last_utf8_bytes(&self.tail, MAX_TAIL_BYTES - DEFAULT_MAX_BYTES / 2).len();
            self.tail.drain(..self.tail.len() - keep);
        }
    }

    /// The output read so far, sanitized, its tail kept (what the job line and the status
    /// tools show, and what an exit message quotes).
    pub fn tail(&self) -> &str {
        &self.tail
    }

    /// Lines so far, an unfinished last line counted (rpi's count).
    pub fn total_lines(&self) -> usize {
        self.completed_lines + usize::from(self.current_line_bytes > 0)
    }

    /// The size of the last line, finished or not (rpi's `last_line_bytes`).
    pub fn last_line_bytes(&self) -> usize {
        if self.current_line_bytes > 0 {
            self.current_line_bytes
        } else {
            self.last_completed_line_bytes
        }
    }

    /// The output as the bash tool shows it: the tail, cut to the tool's limits, with what
    /// was cut.
    pub fn view(&self) -> TruncationResult {
        let tail = truncate_tail(&self.tail, TruncationOptions::default());
        let truncated = self.total_lines() > DEFAULT_MAX_LINES || self.total_bytes > DEFAULT_MAX_BYTES;
        let truncated_by = if truncated {
            tail.truncated_by.or(Some(if self.total_bytes > DEFAULT_MAX_BYTES { TruncationLimit::Bytes } else { TruncationLimit::Lines }))
        } else {
            None
        };
        TruncationResult { truncated, truncated_by, total_lines: self.total_lines(), total_bytes: self.total_bytes, ..tail }
    }
}

/// Drop control characters, ANSI escape sequences and carriage returns the way rpi's capture
/// does, so a job's output reads the same as an inline result.
pub fn sanitize_and_strip_cr(chunk: &str) -> String {
    let mut out = String::with_capacity(chunk.len());
    let mut chars = chunk.chars().peekable();
    while let Some(c) = chars.next() {
        let u = c as u32;
        if c == '\x1b' {
            skip_escape_sequence(&mut chars);
        } else if u == 0x09 || u == 0x0a || u == 0x0d {
            out.push(c);
        } else if u <= 0x1f || (0xfff9..=0xfffb).contains(&u) {
            // other C0 controls and interlinear annotation are dropped
        } else {
            out.push(c);
        }
    }
    out.replace('\r', "")
}

fn skip_escape_sequence(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.peek() {
        Some('[') => {
            chars.next();
            while let Some(c) = chars.next() {
                if (0x40..=0x7e).contains(&(c as u32)) {
                    break;
                }
            }
        }
        Some(']') => {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '\x07' {
                    break;
                }
                if c == '\x1b' {
                    if chars.peek() == Some(&'\\') {
                        chars.next();
                    }
                    break;
                }
            }
        }
        Some('(') | Some(')') => {
            chars.next();
            chars.next();
        }
        Some(_) => {
            chars.next();
        }
        None => {}
    }
}

/// The last `n` non-empty lines of `text`, and how many were taken.
pub fn last_lines(text: &str, n: usize) -> (usize, String) {
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
    let count = lines.len().min(n);
    (count, lines[lines.len() - count..].join("\n"))
}

/// The first `n` non-empty lines of `text`.
pub fn first_lines(text: &str, n: usize) -> String {
    text.lines().filter(|l| !l.trim().is_empty()).take(n).collect::<Vec<_>>().join("\n")
}

/// The job line the bash tool returns when its command becomes a job.
pub fn started_line(record: &JobRecord, lines: usize, tail: &str) -> String {
    let mut out = format!("{} started · still running · {lines} line{} so far", record.name(), if lines == 1 { "" } else { "s" });
    let head = first_lines(tail, START_LINES);
    if !head.is_empty() {
        out.push('\n');
        out.push_str(&head);
        if lines > START_LINES {
            out.push_str(&format!("\n… {lines} lines so far; job_status {} shows the last {STATUS_LINES}", record.id));
        }
    }
    out
}

/// The message an exit carries: `job 7 finished · exit 0 · last 40 lines:` and the lines.
pub fn exit_message(record: &JobRecord, now: i64, lines: usize, tail: &str) -> String {
    let head = record.exit_headline(now);
    if lines == 0 {
        return format!("{head} · no output");
    }
    let (count, text) = last_lines(tail, EXIT_LINES.min(lines));
    let noun = if count == 1 { "line" } else { "lines" };
    if lines > count {
        format!("{head} · last {count} {noun} of {lines}:\n{text}")
    } else {
        format!("{head} · last {count} {noun}:\n{text}")
    }
}

/// What `job_status` and `job_wait` answer: `job 7 · running for 37 s · 120 lines` and the
/// last [`STATUS_LINES`] lines.
pub fn status_line(record: &JobRecord, now: i64, lines: usize, tail: &str) -> String {
    let mut out = format!("{} · {} · {lines} line{}", record.name(), record.state(now), if lines == 1 { "" } else { "s" });
    let (count, text) = last_lines(tail, STATUS_LINES.min(lines));
    if count > 0 {
        out.push_str(&format!("\nlast {count} line{}:\n{text}", if count == 1 { "" } else { "s" }));
    } else {
        out.push_str("\nno output yet");
    }
    out
}

/// A job and its output as the read-only tools show it.
#[derive(Debug, Clone)]
pub struct JobView {
    pub record: JobRecord,
    pub lines: usize,
    /// The tail of the output as read so far.
    pub tail: String,
}

#[derive(Default)]
struct Inner {
    /// Every row of the table, this turn's and the earlier ones (a session's table carries
    /// on from turn to turn, so `job_status` answers for an old job too).
    records: Vec<JobRecord>,
    /// The jobs this turn started: the ones it waits for, delivers and stops.
    own: BTreeSet<u64>,
    /// Finished since the last delivery: exits the runner has not handed to the loop yet.
    pending: BTreeSet<u64>,
    outputs: BTreeMap<u64, OutputState>,
    /// The cancel token of each running job, and its process group.
    controls: BTreeMap<u64, (u32, CancellationToken)>,
    next_id: u64,
    next_file: u64,
}

/// The jobs of one turn or round. One per turn, shared by the bash tool, the job tools, the
/// runner and the turn's abort switch.
pub struct Jobs {
    /// Where the table lives: the turn's control directory, which its commands cannot write
    /// (the table names processes the control plane may kill, so it is the control plane's
    /// record, like the sandbox profile beside it).
    table_dir: PathBuf,
    /// Where the commands' output files live: the turn's state directory.
    output_dir: PathBuf,
    settings: JobSettings,
    turn: String,
    sweep: TurnSweep,
    inner: StdMutex<Inner>,
    /// Bumped on every change; a watcher's receiver sees a change made while it was busy.
    changes: tokio::sync::watch::Sender<u64>,
    /// The runner is between runs, waiting for a job: a steer that arrives now stays queued
    /// for the continuation the next wake starts.
    waiting: AtomicBool,
}

impl Jobs {
    /// Open the job table under a session's (or round's) control directory and the output
    /// directory under its state directory, reading the table a previous turn (or process)
    /// left there. Ids continue where that table ended.
    pub fn open(table_dir: impl Into<PathBuf>, output_dir: impl Into<PathBuf>, settings: JobSettings, turn: &str) -> anyhow::Result<Arc<Jobs>> {
        let (table_dir, output_dir) = (table_dir.into(), output_dir.into());
        for dir in [&table_dir, &output_dir] {
            fs::create_dir_all(dir).map_err(|e| anyhow::anyhow!("cannot create {}: {e}", dir.display()))?;
        }
        let mut records = read_table(&table_dir);
        // A row an earlier turn (or process) left running is not this turn's to wait for.
        // One whose process is gone ended unwatched: it is settled here, its exit unknown.
        // One whose process still runs is a restart's survivor, watched by
        // [`recover_jobs`], which queues its exit for the next turn when it ends.
        let mut settled = false;
        for row in records.iter_mut().filter(|r| r.is_running()) {
            if crate::procs::alive(row.pid) && pid_is_job(row.pid, &row.command) {
                continue;
            }
            row.status = "finished".into();
            row.exit_code = None;
            row.finished_ms = Some(now_ms());
            row.reason = Some(LOST_REASON.to_owned());
            settled = true;
        }
        if settled {
            write_table(&table_dir, &records);
        }
        let next_id = records.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        let sweep = TurnSweep::new(turn).record_at(table_dir.parent().unwrap_or(&table_dir).join("processes-stopped.json"));
        for dir in [&table_dir, &output_dir] {
            sweep.dir(dir.clone());
            if let Some(parent) = dir.parent() {
                sweep.dir(parent.to_path_buf());
            }
        }
        let mut outputs = BTreeMap::new();
        for r in &records {
            outputs.insert(r.id, OutputState::default());
        }
        let (changes, _) = tokio::sync::watch::channel(0u64);
        Ok(Arc::new(Jobs {
            table_dir,
            output_dir,
            settings,
            turn: turn.to_owned(),
            sweep,
            inner: StdMutex::new(Inner { records, own: BTreeSet::new(), pending: BTreeSet::new(), controls: BTreeMap::new(), next_id, next_file: 1, outputs }),
            changes,
            waiting: AtomicBool::new(false),
        }))
    }

    /// The directory the table lives in.
    pub fn dir(&self) -> &Path {
        &self.table_dir
    }

    pub fn settings(&self) -> JobSettings {
        self.settings
    }

    pub fn turn(&self) -> &str {
        &self.turn
    }

    pub fn sweep(&self) -> &TurnSweep {
        &self.sweep
    }

    pub fn started(&self, pid: u32) {
        self.sweep.started(pid);
    }

    pub fn ended(&self, pid: u32) {
        self.sweep.ended(pid);
    }

    /// A receiver that sees every change from now on ([`Jobs::wait_change`]).
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Wait for the next change. A change made while this waiter was busy is seen at once.
    pub async fn wait_change(rx: &mut tokio::sync::watch::Receiver<u64>) {
        let _ = rx.changed().await;
    }

    /// A steer landed for a runner that waits: wake it so it starts the continuation.
    pub fn wake(&self) {
        self.bump();
    }

    fn bump(&self) {
        self.changes.send_modify(|n| *n += 1);
    }

    /// A fresh file for a command's output, before anyone knows whether it becomes a job.
    /// It is renamed to `<id>.log` when it does, and to `inline-<ms>-<n>.log` when the command
    /// ended inline and its output was cut (the file the result then names).
    pub fn new_output(&self) -> PathBuf {
        let n = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let n = inner.next_file;
            inner.next_file += 1;
            n
        };
        self.output_dir.join(format!("pending-{n}.log"))
    }

    /// The output file of an inline result that was cut, under a name that says what it is
    /// and names no other turn's: the time it was kept, so a later turn's cut output never
    /// replaces the file an earlier result named.
    pub fn keep_inline(&self, pending: &Path) -> PathBuf {
        let kept = self.output_dir.join(pending.file_name().map(|n| format!("inline-{}-{}", now_ms(), n.to_string_lossy().replace("pending-", ""))).unwrap_or_default());
        if kept != pending && fs::rename(pending, &kept).is_ok() { kept } else { pending.to_path_buf() }
    }

    /// The command outlived the call: give it an id, its own output file and a row in the
    /// table. `cancel` is how the job is stopped.
    pub fn register(&self, command: &str, pid: u32, output: &Path, cancel: CancellationToken, started_ms: i64) -> JobRecord {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id += 1;
        let path = self.output_dir.join(format!("{id}.log"));
        let output = if fs::rename(output, &path).is_ok() { path } else { output.to_path_buf() };
        let record = JobRecord {
            id,
            pid,
            command: command.to_owned(),
            started_ms,
            output,
            status: "running".into(),
            exit_code: None,
            finished_ms: None,
            reason: None,
            turn: self.turn.clone(),
        };
        // What the command printed before it became a job counts from here.
        inner.records.push(record.clone());
        inner.own.insert(id);
        inner.controls.insert(id, (pid, cancel));
        write_table(&self.table_dir, &inner.records);
        record
    }

    /// The process ended. The first terminal state stands: a job that was stopped keeps the
    /// stop and its reason, whatever the watcher sees after the kill.
    pub fn finish(&self, id: u64, exit_code: Option<i32>, status: &str, reason: Option<&str>) -> Option<JobRecord> {
        let done = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.controls.remove(&id);
            if let Some(output) = inner.outputs.get_mut(&id) {
                output.close();
            }
            let mut record = inner.records.iter().find(|r| r.id == id)?.clone();
            if !record.is_running() {
                return Some(record);
            }
            record.status = status.to_owned();
            record.exit_code = exit_code;
            record.finished_ms = Some(now_ms());
            record.reason = reason.map(str::to_owned);
            if let Some(row) = inner.records.iter_mut().find(|r| r.id == id) {
                *row = record.clone();
            }
            inner.pending.insert(id);
            write_table(&self.table_dir, &inner.records);
            record
        };
        // The file may have been cut to its last bytes: what was read of it before no longer
        // lines up with it, so the next read starts over.
        trim_output(&done.output);
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).outputs.insert(id, OutputState::default());
        self.bump();
        Some(done)
    }

    /// The jobs this turn started that still run.
    pub fn running(&self) -> Vec<JobRecord> {
        // One lock, read once: `owns` takes the same lock, so it is not called under it.
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.records.iter().filter(|r| r.is_running() && inner.own.contains(&r.id)).cloned().collect()
    }

    pub fn has_running(&self) -> bool {
        !self.running().is_empty()
    }

    /// Whether this turn started job `id`.
    pub fn owns(&self, id: u64) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).own.contains(&id)
    }

    /// The jobs this turn stopped (at a stop, or when it ended).
    pub fn own_stopped(&self) -> Vec<JobRecord> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.records.iter().filter(|r| r.status == "stopped" && inner.own.contains(&r.id)).cloned().collect()
    }

    /// An exit arrived that the runner has not taken yet.
    pub fn has_pending(&self) -> bool {
        !self.inner.lock().unwrap_or_else(|e| e.into_inner()).pending.is_empty()
    }

    pub fn record(&self, id: u64) -> Option<JobRecord> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).records.iter().find(|r| r.id == id).cloned()
    }

    /// Every table row, oldest first.
    pub fn records(&self) -> Vec<JobRecord> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).records.clone()
    }

    /// The exits that arrived since the last call, oldest first, marked as handed over.
    pub fn take_pending(&self) -> Vec<JobRecord> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let ids = std::mem::take(&mut inner.pending);
        inner.records.iter().filter(|r| ids.contains(&r.id)).cloned().collect()
    }

    /// Stop every running job: its process group is killed and its row says why. The rows
    /// are returned; the watchers reap the processes.
    pub fn stop_all(&self, reason: &str) -> Vec<JobRecord> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<u64> = inner.records.iter().filter(|r| r.is_running() && inner.own.contains(&r.id)).map(|r| r.id).collect();
        let mut stopped = Vec::new();
        for id in ids {
            if let Some((pid, cancel)) = inner.controls.remove(&id) {
                cancel.cancel();
                kill_group(pid);
            }
            if let Some(record) = inner.records.iter_mut().find(|r| r.id == id) {
                record.status = "stopped".into();
                record.reason = Some(reason.to_owned());
                record.finished_ms = Some(now_ms());
                stopped.push(record.clone());
            }
        }
        write_table(&self.table_dir, &inner.records);
        drop(inner);
        self.bump();
        stopped
    }

    /// A round that runs again after the control plane died under it finds the job the
    /// earlier run left still running, watched by nobody (its watcher died with the process,
    /// so not even its timeout would end it): its process group is killed and its row says
    /// why. A session does not call this: the serve start watches its survivors instead
    /// ([`recover_jobs`]) and queues their exits for the next turn.
    pub fn stop_survivors(&self, reason: &str) -> Vec<JobRecord> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut stopped = Vec::new();
        for record in inner.records.iter_mut().filter(|r| r.is_running()) {
            if crate::procs::alive(record.pid) && pid_is_job(record.pid, &record.command) {
                kill_group(record.pid);
            }
            record.status = "stopped".into();
            record.reason = Some(reason.to_owned());
            record.finished_ms = Some(now_ms());
            stopped.push(record.clone());
        }
        if !stopped.is_empty() {
            write_table(&self.table_dir, &inner.records);
        }
        drop(inner);
        self.bump();
        stopped
    }

    /// Stop one job this turn started.
    pub fn stop(&self, id: u64, reason: &str) -> Option<JobRecord> {
        let stopped = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !inner.own.contains(&id) {
                return inner.records.iter().find(|r| r.id == id).cloned();
            }
            if let Some((pid, cancel)) = inner.controls.remove(&id) {
                cancel.cancel();
                kill_group(pid);
            }
            let mut record = inner.records.iter().find(|r| r.id == id)?.clone();
            if record.is_running() {
                record.status = "stopped".into();
                record.reason = Some(reason.to_owned());
                record.finished_ms = Some(now_ms());
                if let Some(row) = inner.records.iter_mut().find(|r| r.id == id) {
                    *row = record.clone();
                }
                write_table(&self.table_dir, &inner.records);
            }
            Some(record)
        };
        self.bump();
        stopped
    }

    /// A job and what its output file holds so far.
    pub fn view(&self, id: u64) -> Option<JobView> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let record = inner.records.iter().find(|r| r.id == id).cloned()?;
        let output = inner.outputs.entry(id).or_default();
        output.poll(&record.output);
        Some(JobView { record, lines: output.total_lines(), tail: output.tail.clone() })
    }

    /// The runner is between runs, waiting for a job. While it is, a steer stays queued for
    /// the continuation ([`crate::turn::Running::steer`]).
    pub fn set_waiting(&self, waiting: bool) {
        self.waiting.store(waiting, Ordering::SeqCst);
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting.load(Ordering::SeqCst)
    }

    /// `job_status` and `job_wait`: read-only, for every permission.
    pub fn tools(self: &Arc<Self>) -> Vec<Arc<dyn AgentTool>> {
        vec![
            Arc::new(JobStatusTool {
                jobs: self.clone(),
                schema: job_tool_schema("job_status", "Answer at once with a job's state: running for how long, how many lines of output, and the last 10 lines (or its exit). `id` is the number in \"job 7 started\"."),
            }),
            Arc::new(JobWaitTool::new(self, Duration::from_secs(JOB_WAIT_S))),
        ]
    }

    fn lookup(&self, params: &Value) -> Result<u64, AgentError> {
        let id = params
            .get("id")
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok())))
            .ok_or_else(|| AgentError::tool("job id is required: the number in \"job 7 started\""))?;
        if self.record(id).is_none() {
            return Err(AgentError::tool(format!("there is no job {id} here: the ids are those in \"job N started\"")));
        }
        Ok(id)
    }

    fn answer(&self, id: u64) -> AgentToolResult {
        let Some(view) = self.view(id) else {
            return text_result(format!("there is no job {id} here"), json!({ "id": id, "status": "unknown" }));
        };
        let now = now_ms();
        let text = status_line(&view.record, now, view.lines, &view.tail);
        let mut details = json!({ "id": id, "status": view.record.status, "lines": view.lines });
        if let Some(code) = view.record.exit_code {
            details["exit_code"] = json!(code);
        }
        text_result(text, details)
    }
}

fn job_tool_schema(name: &str, description: &str) -> Tool {
    Tool {
        name: name.into(),
        description: description.into(),
        parameters: Schema::new(json!({
            "type": "object",
            "properties": { "id": { "type": "integer", "description": "The job's number, as in \"job 7 started\"." } },
            "required": ["id"],
            "additionalProperties": false
        })),
        constrained_sampling: None,
    }
}

fn text_result(text: String, details: Value) -> AgentToolResult {
    AgentToolResult { content: vec![TextContentOrImage::text(text)], details, usage: None, added_tool_names: vec![], terminate: false }
}

struct JobStatusTool {
    jobs: Arc<Jobs>,
    schema: Tool,
}

#[async_trait]
impl AgentTool for JobStatusTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "job_status"
    }
    async fn execute(&self, _id: &str, params: Value, _signal: CancellationToken, _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>) -> Result<AgentToolResult, AgentError> {
        let id = self.jobs.lookup(&params)?;
        Ok(self.jobs.answer(id))
    }
}

struct JobWaitTool {
    jobs: Arc<Jobs>,
    schema: Tool,
    wait: Duration,
}

impl JobWaitTool {
    fn new(jobs: &Arc<Jobs>, wait: Duration) -> Self {
        Self {
            jobs: jobs.clone(),
            schema: job_tool_schema(
                "job_wait",
                &format!("Wait for a job to end, up to {JOB_WAIT_S} s, then answer once with its state (its exit and the last 10 lines, or that it still runs). You are told when a job ends anyway, so do not call it in a loop: once when you have nothing else to do; a job that outlives the wait reports its exit by itself."),
            ),
            wait,
        }
    }
}

#[async_trait]
impl AgentTool for JobWaitTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }
    fn label(&self) -> &str {
        "job_wait"
    }
    async fn execute(&self, _id: &str, params: Value, signal: CancellationToken, _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>) -> Result<AgentToolResult, AgentError> {
        let id = self.jobs.lookup(&params)?;
        let mut changes = self.jobs.subscribe();
        let ended = async {
            loop {
                if self.jobs.record(id).is_some_and(|r| !r.is_running()) {
                    return;
                }
                Jobs::wait_change(&mut changes).await;
            }
        };
        tokio::select! {
            _ = tokio::time::sleep(self.wait) => {}
            _ = signal.cancelled() => return Err(AgentError::Abort),
            _ = ended => {}
        }
        Ok(self.jobs.answer(id))
    }
}

/// Every job table under `dir`, each once. A job table lives under a control directory, never
/// under a checkout's build output, its dependencies or a command's package caches (a round's
/// or a session's `home/.cargo` holds thousands of crates), so those are not walked.
fn tables_under(dir: &Path, seen: &mut BTreeSet<PathBuf>) -> Vec<PathBuf> {
    fn walk(dir: &Path, seen: &mut BTreeSet<PathBuf>, out: &mut Vec<PathBuf>, depth: usize) {
        if depth > 8 {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            match entry.file_type() {
                Ok(t) if t.is_dir() => {
                    if matches!(name.to_str(), Some("target" | "node_modules" | ".git" | ".cargo" | ".rustup")) {
                        continue;
                    }
                    walk(&path, seen, out, depth + 1)
                }
                Ok(t) if t.is_file() => {
                    if name == TABLE_FILE && seen.insert(path.clone()) {
                        out.push(path);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, seen, &mut out, 0);
    out
}

/// Stop every running job whose table lives under one of `dirs` (a task's run directory and
/// worktrees at close, an ended session's directory), for `reason` (on each row). The process
/// group is killed and the row says it was stopped. Returns what the sweep records per process:
/// the pid, the command, the table it was found in, and whether the process is gone. A row
/// whose pid now belongs to another process is marked stopped and left alone ([`pid_is_job`]).
pub fn stop_jobs_under(dirs: &[&Path], grace: Duration, reason: &str) -> Vec<Value> {
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    for dir in dirs {
        for table in tables_under(dir, &mut seen) {
            let dir = table.parent().unwrap_or(Path::new(".")).to_path_buf();
            let records = read_table(&dir);
            let running: Vec<JobRecord> = records.iter().filter(|r| r.is_running()).cloned().collect();
            if running.is_empty() {
                continue;
            }
            for record in running {
                let gone = !pid_is_job(record.pid, &record.command) || kill_and_wait(record.pid, grace);
                found.push(json!({
                    "pid": record.pid,
                    "command": record.command,
                    "home": dir.display().to_string(),
                    "job": record.id,
                    "stopped": gone,
                }));
            }
            let mut updated = records;
            for row in updated.iter_mut().filter(|r| r.is_running()) {
                row.status = "stopped".into();
                row.reason = Some(reason.to_owned());
                row.finished_ms = Some(now_ms());
            }
            write_table(&dir, &updated);
        }
    }
    found
}

/// What a restart did with the jobs it found (see [`recover_jobs`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Recovered {
    /// Rows marked finished: the process was gone.
    pub finished: usize,
    /// Rows whose process survived the restart and are watched until they end.
    pub watching: usize,
}

/// Serve start: the job tables a restart finds. For every chat session's table under the
/// data directory a job that still reads `running` is settled: one whose process is gone is
/// marked finished (its exit is unknown: the process that watched it died) and its output is
/// queued for the session's next turn; one whose process survived the restart is watched
/// until it ends, then queued the same way. `queue(session id, record, text)` writes that
/// message where the next turn delivers it; the control plane knows the transcript.
pub async fn recover_jobs<F, Fut>(data_dir: &Path, queue: F) -> anyhow::Result<Recovered>
where
    F: Fn(String, JobRecord, String) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let mut recovered = Recovered::default();
    let mut seen = BTreeSet::new();
    for table in tables_under(&data_dir.join("sessions"), &mut seen) {
        let dir = table.parent().unwrap_or(Path::new(".")).to_path_buf();
        // <data>/sessions/<id>/control/jobs/table.json
        let Some(id) = dir.ancestors().nth(2).and_then(|a| a.file_name()).map(|n| n.to_string_lossy().into_owned()) else { continue };
        let records = read_table(&dir);
        let mut updated = records.clone();
        let mut messages: Vec<(JobRecord, String)> = Vec::new();
        for record in records.iter().filter(|r| r.is_running()) {
            let row = updated.iter_mut().find(|r| r.id == record.id).unwrap();
            // The process is the job's only while its command line still says so: a pid the
            // system reused for something else is not watched, and is never killed.
            if crate::procs::alive(record.pid) && pid_is_job(record.pid, &record.command) {
                // The process outlived the control plane and still writes its output file:
                // watch it until it ends, and no longer than the round's job timeout counted
                // from its start (the watcher that would have ended it at its own timeout
                // is gone).
                let (dir, rec, queue, id) = (dir.clone(), record.clone(), queue.clone(), id.clone());
                tokio::spawn(async move {
                    let limit = Duration::from_millis((ROUND_JOB_TIMEOUT_S * 1000) as u64).saturating_sub(Duration::from_millis((now_ms() - rec.started_ms).max(0) as u64));
                    let deadline = Instant::now() + limit + Duration::from_secs(60);
                    // Still the job's only while its command line says so: once the process
                    // is gone its number may be another's, which is never waited for or killed.
                    let still = |rec: &JobRecord| crate::procs::alive(rec.pid) && pid_is_job(rec.pid, &rec.command);
                    while still(&rec) && Instant::now() < deadline {
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    }
                    if still(&rec) {
                        kill_group(rec.pid);
                    }
                    let (row, text) = settle_row(&dir, rec.id, "finished", Some(RESTART_REASON));
                    if let Some(row) = row {
                        queue(id, row, text).await;
                    }
                });
                recovered.watching += 1;
                continue;
            }
            row.status = "finished".into();
            row.exit_code = None;
            row.finished_ms = Some(now_ms());
            row.reason = Some(RESTART_REASON.to_owned());
            recovered.finished += 1;
            let view = read_output(&record.output);
            messages.push((row.clone(), exit_message(row, now_ms(), view.0, &view.1)));
        }
        if updated != records {
            write_table(&dir, &updated);
        }
        for (row, text) in messages {
            queue(id.clone(), row, text).await;
        }
    }
    Ok(recovered)
}

const RESTART_REASON: &str = "the control plane restarted while it ran; its exit was not recorded";
/// Why a row an earlier turn left running was settled with no exit: its watcher is gone.
const LOST_REASON: &str = "the turn that watched it ended before it did; its exit was not recorded";

/// Mark one row of a table on disk as ended and read its output: the row and its exit message.
fn settle_row(dir: &Path, id: u64, status: &str, reason: Option<&str>) -> (Option<JobRecord>, String) {
    let records = read_table(dir);
    let mut updated = records.clone();
    for row in updated.iter_mut().filter(|r| r.id == id) {
        if row.is_running() {
            row.status = status.to_owned();
            row.reason = reason.map(str::to_owned);
            row.finished_ms = Some(now_ms());
        }
    }
    if updated != records {
        write_table(dir, &updated);
    }
    let Some(row) = updated.into_iter().find(|r| r.id == id) else { return (None, String::new()) };
    let output = read_output(&row.output);
    let text = exit_message(&row, now_ms(), output.0, &output.1);
    (Some(row), text)
}

/// Keep the last [`MAX_OUTPUT_FILE_BYTES`] of a finished job's output file; a smaller file
/// is left as it is.
pub fn trim_output(path: &Path) {
    let Ok(mut file) = File::open(path) else { return };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return };
    if len <= MAX_OUTPUT_FILE_BYTES || file.seek(SeekFrom::Start(len - MAX_OUTPUT_FILE_BYTES)).is_err() {
        return;
    }
    let mut tail = Vec::new();
    if file.read_to_end(&mut tail).is_err() {
        return;
    }
    let tmp = path.with_extension("log.trim");
    if fs::write(&tmp, tail).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

/// A whole output file as `(lines, tail)`.
fn read_output(path: &Path) -> (usize, String) {
    let mut state = OutputState::default();
    state.drain(path);
    state.close();
    (state.total_lines(), state.tail)
}

#[cfg(test)]
mod tests;

// ---- the runner's side: delivering exits and continuing the loop ------------------------

/// The handle of one harness run: the prompt's result, or the task's failure. `None` is the
/// runner waiting for a job with no run in flight.
pub type RunHandle = tokio::task::JoinHandle<rpi_harness::result::HarnessResult<rpi_harness::agent_harness::RunResult>>;

/// Continue the loop with what the steering queue holds (a job's exit, a person's steer):
/// an empty prompt starts a run whose first step drains the queue.
pub fn continue_run(harness: &rpi_harness::agent_harness::AgentHarness) -> RunHandle {
    let h = harness.clone();
    tokio::spawn(async move { h.prompt_messages(Vec::new()).await })
}

/// Await the run a runner holds, or nothing while it waits for a job.
pub async fn await_run(run: Option<&mut RunHandle>) -> Result<rpi_harness::result::HarnessResult<rpi_harness::agent_harness::RunResult>, tokio::task::JoinError> {
    match run {
        Some(h) => h.await,
        None => std::future::pending().await,
    }
}

/// The transcript entry type of a job exit delivered to the loop, or of a job stopped when
/// its turn ended. It names the queue entry of the delivered message, so the reader hides
/// that message and shows the job row instead.
pub const JOB_ENTRY_TYPE: &str = "sandbar.job";

/// The `sandbar.job` entry of a record: `delivered` names the queue entry the loop will
/// write the exit under; `stopped` has none.
pub fn job_entry(record: &JobRecord, entry_id: &str, status: &str) -> Value {
    json!({
        "entry_id": entry_id,
        "id": record.id,
        "command": record.command,
        "started_ms": record.started_ms,
        "finished_ms": record.finished_ms,
        "exit_code": record.exit_code,
        "job_status": record.status,
        "status": status,
        "reason": record.reason,
    })
}

/// The job a bash tool result announces (`details.job`): its id, command and start.
pub fn job_of(result: &AgentToolResult) -> Option<(u64, String, i64)> {
    let job = result.details.get("job")?;
    Some((job.get("id")?.as_u64()?, job.get("command").and_then(Value::as_str).unwrap_or("").to_owned(), job.get("started_ms").and_then(Value::as_i64).unwrap_or(0)))
}

/// The exits steered into the loop and not yet known to be delivered: the queue entry id the
/// loop writes the exit under, with the job's row and the exit's text (how the queue shows
/// it, so a delivered exit can be told from one still waiting).
pub type JobExits = BTreeMap<String, (JobRecord, String)>;

/// Hand every exit that arrived to the loop through the steering queue, and say so on the
/// stream (the chat's job row ends when the job does).
pub async fn deliver_exits<F: FnMut(crate::turn::StreamEvent)>(harness: &rpi_harness::agent_harness::AgentHarness, jobs: &Jobs, job_exits: &mut JobExits, on_event: &mut F) {
    for record in jobs.take_pending() {
        let Some(view) = jobs.view(record.id) else { continue };
        let text = crate::tools::job_exit_message(&record, &view);
        on_event(crate::turn::StreamEvent::Job { id: record.id, phase: "end".into(), summary: text.clone(), started_ms: record.started_ms });
        let message = rpi_agent::AgentMessage::User(rpi_ai::types::UserMessage::new(rpi_ai::types::UserContent::Text(text.clone()), now_ms()));
        match harness.steer(message).await {
            Ok(queued) => {
                let mut entry = job_entry(&record, &queued.entry_id, "delivered");
                entry["text"] = Value::String(text.clone());
                let _ = harness.append_custom_entry(JOB_ENTRY_TYPE, Some(entry)).await;
                job_exits.insert(queued.entry_id, (record, text));
            }
            Err(e) => eprintln!("[jobs] cannot deliver the exit of {} to the loop: {e}", record.name()),
        }
    }
}

/// Whether the steering queue holds anything (a job's exit, a person's steer).
pub async fn queued_any(harness: &rpi_harness::agent_harness::AgentHarness) -> bool {
    harness.queued_messages().await.map(|q| !q.is_empty()).unwrap_or(false)
}

/// Drop from `job_exits` every exit the loop already delivered: it is no longer in the
/// queue. The queue shows a message by its text, which is how an exit is told here.
async fn forget_delivered(harness: &rpi_harness::agent_harness::AgentHarness, job_exits: &mut JobExits) -> bool {
    let Ok(queued) = harness.queued_messages().await else { return !job_exits.is_empty() };
    job_exits.retain(|_, (_, text)| queued.texts().any(|t| t == text));
    !queued.is_empty()
}

/// What the runner does once a run ended without a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// Start a run: an exit or a steer is queued for the loop.
    Run,
    /// Wait: a job still runs and nothing is queued for the loop.
    Wait,
    /// The turn is over: no job runs and nothing is queued.
    Ended,
}

/// After a run ends (or while the runner waits): deliver the exits that arrived, then
/// decide. The waiting flag says which it is: set while the runner has no run in flight and
/// a job still runs, cleared when a continuation starts or the turn is over.
pub async fn settle_after_run<F: FnMut(crate::turn::StreamEvent)>(harness: &rpi_harness::agent_harness::AgentHarness, jobs: &Jobs, job_exits: &mut JobExits, on_event: &mut F) -> After {
    loop {
        deliver_exits(harness, jobs, job_exits, on_event).await;
        if forget_delivered(harness, job_exits).await {
            jobs.set_waiting(false);
            return After::Run;
        }
        if jobs.has_running() {
            jobs.set_waiting(true);
            return After::Wait;
        }
        // A job may have ended between the delivery and this line: look once more.
        if jobs.has_pending() {
            continue;
        }
        jobs.set_waiting(false);
        return After::Ended;
    }
}

/// The end of a turn: jobs still running are stopped (the turn is over: a stop, a stall or
/// an error) and every job this turn stopped gets its transcript entry, so the reader shows
/// its row as stopped (and the stream ends the job's row the same way); exits the loop never
/// took are queued for the next turn as ordinary messages.
pub async fn close_jobs<F: FnMut(crate::turn::StreamEvent)>(harness: &rpi_harness::agent_harness::AgentHarness, jobs: &Jobs, job_exits: JobExits, reason: &str, on_event: &mut F) {
    jobs.set_waiting(false);
    jobs.stop_all(reason);
    jobs.sweep().finish();
    for record in jobs.own_stopped() {
        let _ = harness.append_custom_entry(JOB_ENTRY_TYPE, Some(job_entry(&record, "", "stopped"))).await;
        let summary = record.exit_headline(now_ms());
        on_event(crate::turn::StreamEvent::Job { id: record.id, phase: "end".into(), summary, started_ms: record.started_ms });
    }
    for (entry_id, (_, text)) in job_exits {
        let _ = harness.cancel_queued(&entry_id).await;
        let _ = harness.append_custom_entry(crate::transcript::STEER_ENTRY_TYPE, Some(json!({ "entry_id": entry_id, "text": text, "status": "queued" }))).await;
        on_event(crate::turn::StreamEvent::Queued(text));
    }
}
