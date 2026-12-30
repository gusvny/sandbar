//! One tool call as the chat shows it: pending → running → done or failed, with the text
//! that goes on the row and the elapsed time while it runs.

use crate::state::{AssistantPart, ToolRow};
use crate::strings;

/// How a tool call stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolPhase {
    /// Announced, not yet started (the stream has no such phase today; kept for it).
    Pending,
    /// Started and not ended.
    Running,
    /// Ended well.
    Done,
    /// Ended with an error.
    Failed,
}

/// Rows of the argument shown before the row is expanded.
pub const ARGUMENT_LINES: usize = 2;
/// Lines of a finished call's result shown before the row is expanded. A longer result
/// shows these three and a `+N lines` row that opens it.
pub const RESULT_LINES: usize = 3;
/// Characters of the result kept on the row.
pub const RESULT_CHARS: usize = 400;
/// Characters of the argument kept on the running row.
pub const ARGUMENT_CHARS: usize = 240;
/// Past this many seconds a running turn also says how many tool calls it made.
pub const LONG_TURN_SECS: i64 = 30;

/// A result worth showing: anything but a bare status word (`ok`, `done`, `success`), and
/// never the old adapter's bare `error` (it named no error and hid the result).
pub fn result_shown(result: &str) -> bool {
    !matches!(result.trim().to_ascii_lowercase().as_str(), "" | "ok" | "done" | "success" | "error")
}

impl ToolRow {
    /// A `tool` event with phase `start`: `summary` is the argument (for `bash`, the command).
    pub fn start(name: impl Into<String>, summary: impl Into<String>, now_ms: i64) -> Self {
        ToolRow { name: name.into(), headline: None, arg: summary.into(), result: None, failed: false, started_ms: now_ms, ended_ms: None, expanded: false }
    }

    pub fn from_arguments(name: impl Into<String>, arguments: Option<&serde_json::Value>, now_ms: i64) -> Self {
        let name = name.into();
        let mut row = ToolRow::start(name.clone(), argument_of(arguments), now_ms);
        row.headline = headline_of(&name, arguments);
        row
    }

    pub fn with_headline(mut self, headline: Option<String>) -> Self {
        if self.headline.is_none() && description_key(&self.name).is_some() {
            self.headline = headline.and_then(|h| headline_trimmed(&h));
        }
        self
    }

    /// A tool call read back from a transcript: `arguments` is the call's JSON and
    /// `result` its output, when the transcript has one. The row is finished (history has
    /// no running call), and its clock is zero because the transcript keeps no start time.
    pub fn from_transcript(call: &serde_json::Value) -> Option<Self> {
        let name = call.get("name").and_then(serde_json::Value::as_str)?;
        let mut row = ToolRow::from_arguments(name, call.get("arguments"), 0);
        row.finish(call.get("result").and_then(serde_json::Value::as_str).unwrap_or(""), 0);
        // The transcript records whether the call failed, so its verdict wins both ways:
        // a successful call that only prints an `error:` line stays done, and a failed one
        // whose text does not read like an error is still marked. A transcript without the
        // field (older sessions) keeps the reading of the result's first line.
        if let Some(failed) = call.get("is_error").and_then(serde_json::Value::as_bool) {
            row.failed = failed;
        }
        Some(row)
    }

    /// A `tool` event with phase `end`: `summary` is the result. An empty result keeps
    /// the argument on the row so the call stays recognisable.
    pub fn finish(&mut self, summary: &str, now_ms: i64) {
        if !summary.is_empty() {
            self.result = Some(summary.to_owned());
        }
        self.failed = looks_failed(summary);
        self.ended_ms = Some(now_ms);
    }

    pub fn ended(&self) -> bool {
        self.ended_ms.is_some()
    }

    pub fn phase(&self) -> ToolPhase {
        match (self.ended(), self.failed) {
            (false, _) => ToolPhase::Running,
            (true, false) => ToolPhase::Done,
            (true, true) => ToolPhase::Failed,
        }
    }

    /// Milliseconds the call has taken (or took), never negative.
    pub fn elapsed_ms(&self, now_ms: i64) -> i64 {
        let end = self.ended_ms.unwrap_or(now_ms);
        (end - self.started_ms).max(0)
    }

    /// The elapsed time as the UI says it: `12 s`, `1 m 3 s`.
    pub fn elapsed_text(&self, now_ms: i64) -> String {
        strings::duration(self.elapsed_ms(now_ms) as f64 / 1000.0)
    }

    /// What the running row shows next to the name: the argument's first lines.
    pub fn argument_headline(&self) -> String {
        head(&self.arg, ARGUMENT_LINES, ARGUMENT_CHARS)
    }

    /// What the ended row shows: the result's first lines (up to three), or the argument if
    /// there was no result. A failed row puts its exit code / error line first; a transcript
    /// that only marks the call failed has the error line added, never a bare `error`.
    pub fn result_collapsed(&self) -> String {
        match &self.result {
            Some(r) if result_shown(r) => {
                let text = if self.failed { failure_first(r) } else { r.clone() };
                head_lines(&text, RESULT_LINES, RESULT_CHARS)
            }
            _ => head(&self.arg, 1, RESULT_CHARS),
        }
    }

    /// The result's meaningful lines, with a failed row's first failing line in front.
    pub fn result_lines(&self) -> Vec<String> {
        match &self.result {
            Some(r) if result_shown(r) => {
                let text = if self.failed { failure_first(r) } else { r.clone() };
                text.lines().filter(|l| !l.trim().is_empty()).map(str::to_owned).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The first `n` meaningful lines, cut to the row's character budget.
    pub fn result_preview(&self, n: usize) -> Vec<String> {
        let lines = self.result_lines();
        let mut out = Vec::new();
        let mut chars = 0usize;
        for line in lines.into_iter().take(n) {
            if chars >= RESULT_CHARS {
                break;
            }
            let line = truncate(&line, RESULT_CHARS - chars);
            chars += line.chars().count();
            out.push(line);
        }
        out
    }

    /// How many meaningful lines the result has beyond the preview: the `+N lines` row.
    pub fn result_overflow(&self, n: usize) -> usize {
        self.result_lines().len().saturating_sub(n)
    }

    /// Whether the result is longer than the collapsed preview (a `+N lines` row opens it).
    pub fn result_is_long(&self) -> bool {
        self.result_lines().len() > RESULT_LINES
    }

    /// Whether the result reads as code: a traceback, an `error:` line, or a `file:line`.
    /// The view draws those in the monospace face, keeping the file:line intact.
    pub fn result_code_like(&self) -> bool {
        self.failed || self.result.as_deref().is_some_and(code_like)
    }

    /// What the ended row shows in one line. Kept for the old rows; `result_collapsed` is
    /// what the chat now draws.
    pub fn result_headline(&self) -> String {
        match &self.result {
            Some(r) if result_shown(r) => head(r, 1, RESULT_CHARS),
            _ => head(&self.arg, 1, RESULT_CHARS),
        }
    }

    /// Whether the row's "Result" part is worth a line: the adapter summarizes a call that
    /// ended well as `ok`, which says nothing beyond the `ok` the row header already shows.
    pub fn shows_result(&self) -> bool {
        self.result.as_deref().is_some_and(result_shown)
    }

    /// Whether the call ran long enough to be worth showing its duration after it ended.
    pub fn show_duration(&self) -> bool {
        self.elapsed_ms(i64::MAX) >= 1000
    }

    /// The words for what the call is: "running a command" for `bash`, by name otherwise.
    pub fn verb(&self) -> String {
        let id = format!("chat.tool.verb.{}", self.name);
        let text = strings::t(&id);
        if text == strings::MISSING {
            strings::tf("chat.tool.verb.other", &[("name", &self.name)])
        } else {
            text.to_owned()
        }
    }
}

/// The first `lines` lines of `s`, joined with a space and cut to `chars` characters.
pub fn head(s: &str, lines: usize, chars: usize) -> String {
    let joined = s.lines().map(str::trim).filter(|l| !l.is_empty()).take(lines).collect::<Vec<_>>().join(" ");
    truncate(&joined, chars)
}

/// The first `lines` non-empty lines of `s`, kept as lines (so a traceback and its
/// `file:line` stay intact) and cut to `chars` characters.
pub fn head_lines(s: &str, lines: usize, chars: usize) -> String {
    let joined = s.lines().filter(|l| !l.trim().is_empty()).take(lines).map(str::trim_end).collect::<Vec<_>>().join("\n");
    truncate(&joined, chars)
}

/// A failed result whose first line does not already name the failure gets an `error:`
/// line in front. The words are never just `error`.
fn failure_first(result: &str) -> String {
    let first = result.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if first.is_empty() || looks_like_error_line(first) {
        result.to_owned()
    } else {
        format!("error: {}", result.trim_start())
    }
}

/// Whether a line names an error rather than ordinary output.
fn looks_like_error_line(line: &str) -> bool {
    let l = line.trim_start().to_ascii_lowercase();
    ["error", "traceback", "fatal:", "panic:", "exception", "command not found", "no such file", "permission denied", "killed", "timed out", "timeout", "exit"]
        .iter()
        .any(|prefix| l.starts_with(prefix))
}

/// Whether any line of the result looks like code: a traceback, an error line, or a
/// `file:line` location.
pub fn code_like(result: &str) -> bool {
    result.lines().any(|line| {
        let l = line.trim_start();
        let lower = l.to_ascii_lowercase();
        lower.starts_with("traceback")
            || lower.starts_with("error:")
            || lower.starts_with("error ")
            || lower.starts_with("panic:")
            || lower.starts_with("exception")
            || (lower.starts_with("file \"") && lower.contains(", line "))
            || file_line(l)
    })
}

/// `src/main.rs:12` or `/tmp/x.py:3:5`: a path and a line number, not a clock or a ratio.
fn file_line(line: &str) -> bool {
    let t = line.trim();
    let Some((before, after)) = t.rsplit_once(':') else { return false };
    let number: String = after.chars().take_while(char::is_ascii_digit).collect();
    !before.is_empty()
        && !number.is_empty()
        && (after.len() == number.len() || after[number.len()..].starts_with(':'))
        && before.chars().any(|c| c == '.' || c == '/' || c == '\\')
}

/// Cut to `n` characters with an ellipsis, on a character boundary.
pub fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Whether a result reads as a failure. The stream carries no exit code, so the first
/// line's words decide; a plain output is assumed to be a success.
pub fn looks_failed(summary: &str) -> bool {
    let first = summary.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_lowercase();
    if first.is_empty() {
        return false;
    }
    for prefix in ["error", "traceback", "command not found", "fatal:", "killed", "timed out", "timeout", "no such file", "permission denied", "exception", "not sent"] {
        if first.starts_with(prefix) {
            return true;
        }
    }
    if let Some(rest) = first.strip_prefix("exit") {
        let code = rest.trim().trim_start_matches("code").trim_start_matches("status").trim_start_matches(':').trim();
        if let Ok(n) = code.parse::<i32>() {
            return n != 0;
        }
    }
    false
}


/// What a tool call did, as one of the trace's verbs. The verb is the row's second column;
/// a group joins its species into one sentence (`Read 2 files, ran 1 command`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Species {
    Read,
    Run,
    Write,
    Edit,
    Search,
    Open,
    Context,
    Other,
}

/// The row's verb for a species (`Read`, `Ran`, `Searched`, `Edited`, `Wrote`, `Opened`).
pub fn species_verb(species: Species) -> &'static str {
    species.verb()
}

impl Species {
    pub fn of(name: &str) -> Species {
        match name {
            "read" | "read_file" | "list" | "list_dir" => Species::Read,
            "bash" | "shell" | "run" => Species::Run,
            "write" | "write_file" => Species::Write,
            "edit" | "edit_file" => Species::Edit,
            "grep" | "search" | "find" | "web_search" => Species::Search,
            "open_task" | "task" => Species::Open,
            "context_edit" => Species::Context,
            _ => Species::Other,
        }
    }

    fn verb(self) -> &'static str {
        strings::t(match self {
            Species::Read => "tool.verb.read",
            Species::Run => "tool.verb.run",
            Species::Write => "tool.verb.write",
            Species::Edit => "tool.verb.edit",
            Species::Search => "tool.verb.search",
            Species::Open => "tool.verb.open",
            Species::Context => "tool.verb.context",
            Species::Other => "tool.verb.other",
        })
    }

    /// The mixed sentence's later clauses are lower case: `Read 2 files, ran 1 command`.
    fn verb_lower(self) -> String {
        let v = self.verb();
        let mut chars = v.chars();
        match chars.next() {
            Some(first) => first.to_lowercase().chain(chars).collect(),
            None => String::new(),
        }
    }

    fn nouns(self) -> (&'static str, &'static str) {
        let (one, many) = match self {
            Species::Read | Species::Write | Species::Edit => ("tool.noun.file", "tool.noun.files"),
            Species::Run => ("tool.noun.command", "tool.noun.commands"),
            Species::Open => ("tool.noun.task", "tool.noun.tasks"),
            Species::Search => ("tool.noun.search", "tool.noun.searches"),
            Species::Context | Species::Other => ("tool.noun.step", "tool.noun.steps"),
        };
        (strings::t(one), strings::t(many))
    }

    /// `1 file`, `3 files`, `2 commands`.
    fn count_phrase(self, n: usize) -> String {
        let (one, many) = self.nouns();
        format!("{n} {}", if n == 1 { one } else { many })
    }
}

/// A task a call opened: the id and title its result carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedTask {
    pub id: String,
    pub title: String,
}

/// Whether a finished call is `open_task`: it is a row of its own (`Opened <id> · <title>`),
/// never part of a group.
pub fn is_open_row(row: &ToolRow) -> bool {
    matches!(Species::of(&row.name), Species::Open)
}

/// The task an `open_task` result names. The result may be pretty JSON, or that JSON behind
/// a sentence: the first object in it is read.
pub fn opened_task(row: &ToolRow) -> Option<OpenedTask> {
    if !is_open_row(row) {
        return None;
    }
    let result = row.result.as_deref()?;
    let start = result.find('{')?;
    let end = result.rfind('}')?;
    let value: serde_json::Value = serde_json::from_str(&result[start..=end]).ok()?;
    let id = value.get("id").and_then(serde_json::Value::as_str)?.to_owned();
    let title = value.get("title").and_then(serde_json::Value::as_str).unwrap_or("").to_owned();
    Some(OpenedTask { id, title })
}

pub const ARGUMENT_KEYS: [&str; 9] = ["command", "path", "file_path", "pattern", "query", "url", "id", "title", "reason"];

pub fn argument_of(arguments: Option<&serde_json::Value>) -> String {
    match arguments {
        Some(serde_json::Value::Object(o)) => {
            ARGUMENT_KEYS.iter().find_map(|k| o.get(*k).and_then(serde_json::Value::as_str)).map(str::to_owned).unwrap_or_else(|| serde_json::Value::Object(o.clone()).to_string())
        }
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => String::new(),
    }
}

fn description_key(name: &str) -> Option<&'static str> {
    match name {
        "bash" => Some("description"),
        "context_edit" => Some("reason"),
        _ => None,
    }
}

pub fn headline_of(name: &str, arguments: Option<&serde_json::Value>) -> Option<String> {
    let key = description_key(name)?;
    let serde_json::Value::Object(o) = arguments? else { return None };
    headline_trimmed(o.get(key).and_then(serde_json::Value::as_str)?)
}

pub fn row_verb(row: &ToolRow) -> &'static str {
    match (row.name.as_str(), row.headline.is_some()) {
        ("bash", true) => strings::t("tool.name.bash"),
        _ => species_verb(Species::of(&row.name)),
    }
}

fn headline_trimmed(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// The object a row's `what` column shows: the path, command or query it acted on.
pub fn row_object(row: &ToolRow) -> String {
    if let Some(headline) = &row.headline {
        return head(headline, 1, 160);
    }
    match Species::of(&row.name) {
        Species::Search => format!("\"{}\"", unquote(head(&row.arg, 1, 120))),
        Species::Open => opened_task(row).map(|o| o.title).unwrap_or_else(|| head(&row.arg, 1, 120)),
        _ => head(&row.arg, 1, 160),
    }
}

/// The short object a group's second line lists: a file's own name, a command, a query.
fn object_short(row: &ToolRow) -> String {
    if let Some(headline) = &row.headline {
        return head(headline, 1, 120);
    }
    match Species::of(&row.name) {
        Species::Read | Species::Write | Species::Edit => {
            let path = head(&row.arg, 1, 160);
            std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).map(str::to_owned).unwrap_or(path)
        }
        Species::Search => format!("\"{}\"", unquote(head(&row.arg, 1, 120))),
        Species::Open => opened_task(row).map(|o| o.title).unwrap_or_else(|| head(&row.arg, 1, 120)),
        _ => head(&row.arg, 1, 120),
    }
}

fn unquote(s: String) -> String {
    s.trim_matches('"').to_owned()
}

/// The additions and deletions a write/edit result names: `+18 −4`, `(+18, -4)`, or
/// `18 insertions(+), 4 deletions(-)`.
pub fn change_counts(text: &str) -> Option<(u64, u64)> {
    let mut add = None;
    let mut del = None;
    for token in text.split_whitespace() {
        let token = token.trim_matches(|c: char| !(c.is_ascii_digit() || c == '+' || c == '-' || c == '−'));
        if add.is_none() {
            if let Some(rest) = token.strip_prefix('+') {
                add = rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok();
            }
        }
        if del.is_none() {
            if let Some(rest) = token.strip_prefix('−').or_else(|| token.strip_prefix('-')) {
                del = rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok();
            }
        }
    }
    let lower = text.to_ascii_lowercase();
    for (word, is_add) in [("insertions", true), ("additions", true), ("deletions", false), ("removals", false)] {
        let slot = if is_add { &mut add } else { &mut del };
        if slot.is_none() {
            if let Some(ix) = lower.find(word) {
                let before = lower[..ix].trim_end();
                let digits: String = before.chars().rev().take_while(char::is_ascii_digit).collect::<String>().chars().rev().collect();
                if let Ok(n) = digits.parse() {
                    *slot = Some(n);
                }
            }
        }
    }
    match (add, del) {
        (None, None) => None,
        (a, d) => Some((a.unwrap_or(0), d.unwrap_or(0))),
    }
}

/// How many hits a search result names; a result with no count is counted by its lines.
/// `no matches` and `0 hits` are zero.
pub fn search_hits(result: &str) -> usize {
    let lower = result.to_ascii_lowercase();
    if lower.contains("no match") || lower.contains("no hit") || lower.contains("0 hits") || lower.contains("0 matches") {
        return 0;
    }
    for word in ["hits", "hit", "matches", "match", "results", "result"] {
        if let Some(ix) = lower.find(word) {
            let before = lower[..ix].trim_end();
            let digits: String = before.chars().rev().take_while(char::is_ascii_digit).collect::<String>().chars().rev().collect();
            if let Ok(n) = digits.parse() {
                return n;
            }
        }
    }
    result.lines().filter(|l| !l.trim().is_empty()).count()
}

/// A run of consecutive finished tool calls that folds into one summary row. A single
/// finished call stays a row of its own (and is not a group); a running call ends a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolGroup {
    /// First part index in the message's ordered parts (inclusive).
    pub first_part: usize,
    /// One past the last part (exclusive).
    pub end_part: usize,
    /// Ordinal of the first call among the message's tool calls (the Copy row index).
    pub first_tool: usize,
    pub count: usize,
    pub failed: usize,
    /// The names of the tools that failed, in the order they first failed (no repeats).
    pub failed_names: Vec<String>,
    pub started_ms: i64,
    pub ended_ms: i64,
    /// The species in first-appearance order, with how many calls each had.
    pub kinds: Vec<(Species, usize)>,
    /// The short objects, in call order (deduped): the group's second muted line.
    pub objects: Vec<String>,
    /// The additions and deletions the group's edits/writes report, when they say.
    pub additions: u64,
    pub deletions: u64,
    /// The first search's query (without quotes) and the group's total hits.
    pub search_query: Option<String>,
    pub search_hits: usize,
}

impl ToolGroup {
    pub fn elapsed_ms(&self) -> i64 {
        (self.ended_ms - self.started_ms).max(0)
    }

    fn failure_suffix(&self) -> Option<String> {
        (self.failed > 0).then(|| strings::tf("chat.tool.failed_suffix", &[("n", &self.failed.to_string()), ("names", &self.failed_names.join(", "))]))
    }

    /// The row's two columns: the verb (44 px) and the object phrase that follows it.
    pub fn words(&self) -> (String, String) {
        let lead = self.kinds.first().map(|(s, _)| s.verb().to_owned()).unwrap_or_default();
        let mut object = if self.kinds.len() == 1 {
            let (species, n) = self.kinds[0];
            match species {
                Species::Search => {
                    let query = self.search_query.clone().unwrap_or_default();
                    let hits = strings::tf("chat.tool.hits", &[("n", &self.search_hits.to_string())]);
                    if self.search_hits > 0 { format!("\"{query}\" · {hits}") } else { format!("\"{query}\"") }
                }
                Species::Edit | Species::Write if self.additions + self.deletions > 0 => {
                    let counts = strings::tf("chat.tool.changes", &[("add", &self.additions.to_string()), ("del", &self.deletions.to_string())]);
                    format!("{} · {counts}", species.count_phrase(n))
                }
                _ => species.count_phrase(n),
            }
        } else {
            let mut object = String::new();
            for (k, (species, n)) in self.kinds.iter().enumerate() {
                if k > 0 {
                    object.push_str(", ");
                    object.push_str(&species.verb_lower());
                    object.push(' ');
                }
                object.push_str(&species.count_phrase(*n));
            }
            object
        };
        if let Some(suffix) = self.failure_suffix() {
            object.push_str(" · ");
            object.push_str(&suffix);
        }
        (lead, object)
    }

    /// `Read 3 files`, the row's words without the duration column.
    pub fn summary(&self) -> String {
        let (lead, object) = self.words();
        if lead.is_empty() { object } else { format!("{lead} {object}") }
    }

    /// The second muted mono line: `task_tab.rs · kit.rs · chat.rs`.
    pub fn objects_line(&self) -> String {
        let mut seen = Vec::new();
        for object in &self.objects {
            if !object.is_empty() && !seen.contains(object) {
                seen.push(object.clone());
            }
        }
        let joined = seen.join(" · ");
        truncate(&joined, 180)
    }
}

/// The rows of a group in the order the view draws them once it is open: failures first
/// (stable within each half). Each pair is the part index and the call's ordinal in the
/// message, which is what the Copy row and the toggle message use.
pub fn group_rows(parts: &[AssistantPart], group: &ToolGroup) -> Vec<(usize, usize)> {
    let mut rows: Vec<(usize, usize)> = (group.first_part..group.end_part)
        .filter(|part| matches!(parts.get(*part), Some(AssistantPart::Tool(_))))
        .map(|part| (part, group.first_tool + (part - group.first_part)))
        .collect();
    rows.sort_by_key(|(part, _)| !matches!(parts.get(*part), Some(AssistantPart::Tool(t)) if t.failed));
    rows
}

/// Whether a row is a job's (`job 7`, a command that outlived its call): it never folds
/// into a group, so the row that says how long the job ran and how it ended stays in view.
/// A job hangs under the call that started it, never at the top of the trace.
pub fn is_job_row(row: &ToolRow) -> bool {
    row.name.starts_with("job ")
}

pub fn is_context_row(row: &ToolRow) -> bool {
    row.name == "context_edit"
}

/// Whether a job's end reads as a failure. Its sentence starts with the job's name
/// (`job 7 finished · exit 2 · last 1 line:`), so the words `looks_failed` looks for never
/// come first: a non-zero or unknown exit, a timeout and a stop all fail the row.
pub fn job_end_failed(summary: &str) -> bool {
    let first = summary.lines().next().unwrap_or("").to_ascii_lowercase();
    if first.contains("timed out") || first.contains("stopped") || first.contains("exit unknown") {
        return true;
    }
    first.split('·').find_map(|part| part.trim().strip_prefix("exit ")).and_then(|code| code.trim().parse::<i32>().ok()).is_some_and(|code| code != 0)
}

/// The exit a job's result names (`job 7 finished · exit 2 · ...`), when it says one.
pub fn job_exit(result: &str) -> Option<i32> {
    result.split("·").find_map(|part| part.trim().strip_prefix("exit ")).and_then(|code| code.trim().parse::<i32>().ok())
}

/// The groups of consecutive finished calls in a turn, in stream order. A group needs at
/// least two calls; a lone finished call, a running call, a job's row, an `open_task` row
/// and text all break a run.
pub fn tool_groups(parts: &[AssistantPart]) -> Vec<ToolGroup> {
    let mut out = Vec::new();
    let mut tool_ord = 0usize;
    let mut i = 0usize;
    while i < parts.len() {
        match &parts[i] {
            AssistantPart::Text(_) | AssistantPart::Thinking(_) | AssistantPart::Files(_) => i += 1,
            AssistantPart::Tool(row) => {
                if !row.ended() || is_job_row(row) || is_open_row(row) || is_context_row(row) {
                    tool_ord += 1;
                    i += 1;
                    continue;
                }
                let first_tool = tool_ord;
                let mut start = row.started_ms;
                let mut end = row.ended_ms.unwrap_or(row.started_ms);
                let mut count = 0usize;
                let mut failed = 0usize;
                let mut failed_names: Vec<String> = Vec::new();
                let mut kinds: Vec<(Species, usize)> = Vec::new();
                let mut objects: Vec<String> = Vec::new();
                let mut additions = 0u64;
                let mut deletions = 0u64;
                let mut search_query = None;
                let mut hits_total = 0usize;
                let mut j = i;
                while j < parts.len() {
                    match &parts[j] {
                        AssistantPart::Tool(t) if t.ended() && !is_job_row(t) && !is_open_row(t) && !is_context_row(t) => {
                            count += 1;
                            if t.failed {
                                failed += 1;
                                if !failed_names.contains(&t.name) {
                                    failed_names.push(t.name.clone());
                                }
                            }
                            let species = Species::of(&t.name);
                            match kinds.iter_mut().find(|(s, _)| *s == species) {
                                Some((_, n)) => *n += 1,
                                None => kinds.push((species, 1)),
                            }
                            objects.push(object_short(t));
                            if matches!(species, Species::Edit | Species::Write) {
                                if let Some((a, d)) = t.result.as_deref().and_then(change_counts) {
                                    additions += a;
                                    deletions += d;
                                }
                            }
                            if species == Species::Search {
                                if search_query.is_none() {
                                    search_query = Some(unquote(head(&t.arg, 1, 120)));
                                }
                                hits_total += t.result.as_deref().map(search_hits).unwrap_or(0);
                            }
                            start = start.min(t.started_ms);
                            end = end.max(t.ended_ms.unwrap_or(t.started_ms));
                            tool_ord += 1;
                            j += 1;
                        }
                        _ => break,
                    }
                }
                if count >= 2 {
                    out.push(ToolGroup { first_part: i, end_part: j, first_tool, count, failed, failed_names, started_ms: start, ended_ms: end, kinds, objects, additions, deletions, search_query, search_hits: hits_total });
                }
                i = j;
            }
        }
    }
    out
}

/// What the line above the composer says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnStatus {
    /// "Working: running a command for 12 s".
    pub text: String,
    /// "5 tool calls so far", only once the turn ran past `LONG_TURN_SECS`.
    pub tool_count: Option<String>,
}

/// The status line for a session while a turn runs: the step in words, its clock, the
/// model and how much context the conversation occupies — `thinking · 70 s · glm-5.4 · 69k
/// context`. `running` is the tool that is running now (if any). `None` when nothing runs:
/// an idle session shows no status line at all.
pub fn turn_status(
    streaming: bool,
    running: Option<&ToolRow>,
    turn_started_ms: Option<i64>,
    tool_count: usize,
    now_ms: i64,
    model: Option<&str>,
    context_tokens: Option<u64>,
) -> Option<TurnStatus> {
    if !streaming {
        return None;
    }
    let mut pieces = vec![running.map(ToolRow::verb).unwrap_or_else(|| strings::t("chat.status.thinking").to_owned())];
    if let Some(start) = turn_started_ms {
        pieces.push(format!("{} s", (now_ms - start).max(0) / 1000));
    }
    if let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) {
        pieces.push(model.to_owned());
    }
    if let Some(tokens) = context_tokens.filter(|t| *t > 0) {
        pieces.push(format!("{} context", crate::context::compact(tokens)));
    }
    let text = pieces.join(" · ");
    let long = turn_started_ms.is_some_and(|s| now_ms - s >= LONG_TURN_SECS * 1000);
    let tool_count = if long && tool_count > 0 {
        Some(strings::count("chat.status.calls", tool_count as u64, "tool call", "tool calls"))
    } else {
        None
    };
    Some(TurnStatus { text, tool_count })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_ok_result_is_not_a_result_line() {
        let mut t = ToolRow::start("bash", "ls", 0);
        t.finish("ok".into(), 5);
        assert!(!t.shows_result(), "the header already says ok");
        assert_eq!(t.result_headline(), "ls", "the argument stands in");
        let mut t = ToolRow::start("bash", "ls", 0);
        t.finish("27 files".into(), 5);
        assert!(t.shows_result());
        assert_eq!(t.result_headline(), "27 files");
    }

    #[test]
    fn a_tool_row_runs_then_ends() {
        let mut row = ToolRow::start("bash", "cargo test -p core\n Compiling", 1_000);
        assert_eq!(row.phase(), ToolPhase::Running);
        assert!(!row.ended());
        assert_eq!(row.elapsed_ms(13_000), 12_000);
        assert_eq!(row.elapsed_text(13_000), "12 s");
        assert_eq!(row.elapsed_text(74_000), "1 m 13 s");
        assert_eq!(row.argument_headline(), "cargo test -p core Compiling");
        assert_eq!(row.verb(), "running a command");

        row.finish("test result: ok. 31 passed", 14_000);
        assert_eq!(row.phase(), ToolPhase::Done);
        assert_eq!(row.result_headline(), "test result: ok. 31 passed");
        assert_eq!(row.elapsed_text(999_000), "13 s", "after the end the clock stops");
        assert!(row.show_duration());
    }

    #[test]
    fn a_failed_result_is_marked_and_an_empty_one_keeps_the_argument() {
        let mut row = ToolRow::start("read", "src/main.rs", 0);
        row.finish("", 10);
        assert_eq!(row.phase(), ToolPhase::Done);
        assert_eq!(row.result_headline(), "src/main.rs");
        let mut row = ToolRow::start("bash", "ls", 0);
        row.finish("error: permission denied", 10);
        assert_eq!(row.phase(), ToolPhase::Failed);
        assert_eq!(row.verb(), "running a command");
    }

    #[test]
    fn failure_words_on_the_first_line() {
        for bad in ["Error: nope", "traceback (most recent call last)", "exit code 1", "exit: 2", "command not found: foo", "timed out after 30 s", "fatal: not a git repository"] {
            assert!(looks_failed(bad), "{bad}");
        }
        for ok in ["", "  ", "exit 0", "exit code 0", "hello world\nerror later", "3 files changed, errors: 0"] {
            assert!(!looks_failed(ok), "{ok}");
        }
    }

    #[test]
    fn heads_and_truncation() {
        assert_eq!(head("a\nb\nc", 2, 100), "a b");
        assert_eq!(head("  x  \n\ny", 1, 100), "x");
        assert_eq!(truncate("héllo wörld", 6), "héllo…");
        assert_eq!(truncate("héllo wörld", 5), "héll…");
        assert_eq!(truncate("short", 10), "short");
    }

    #[test]
    fn the_status_line_says_what_happens_now() {
        assert_eq!(turn_status(false, None, None, 0, 0, None, None), None, "an idle session has no status line");

        let row = ToolRow::start("bash", "sleep 40", 0);
        let s = turn_status(true, Some(&row), Some(0), 3, 12_000, Some("glm-5.4"), Some(69_000)).unwrap();
        assert_eq!(s.text, "running a command · 12 s · glm-5.4 · 69k context");
        assert_eq!(s.tool_count, None, "under 30 s no count");

        let s = turn_status(true, Some(&row), Some(0), 3, 45_000, Some("glm-5.4"), Some(69_000)).unwrap();
        assert_eq!(s.tool_count.as_deref(), Some("3 tool calls so far"));

        let s = turn_status(true, None, Some(0), 1, 70_000, Some("glm-5.4"), Some(69_000)).unwrap();
        assert_eq!(s.text, "thinking · 70 s · glm-5.4 · 69k context");
        assert_eq!(s.tool_count.as_deref(), Some("1 tool call so far"));
        let s = turn_status(true, None, Some(0), 0, 70_000, None, None).unwrap();
        assert_eq!(s.text, "thinking · 70 s", "model and context are left out when unknown");
        assert_eq!(s.tool_count, None, "nothing to count yet");
    }

    #[test]
    fn a_transcript_tool_call_becomes_a_finished_row() {
        let row = ToolRow::from_transcript(&serde_json::json!({
            "id": "c1", "name": "bash", "arguments": {"command": "cargo test"},
            "result": "test result: ok", "is_error": false
        })).unwrap();
        assert_eq!(row.name, "bash");
        assert_eq!(row.arg, "cargo test");
        assert_eq!(row.phase(), ToolPhase::Done);
        assert_eq!(row.result_headline(), "test result: ok");
        let failed = ToolRow::from_transcript(&serde_json::json!({
            "name": "read", "arguments": {"path": "gone"}, "result": "no such file", "is_error": true
        })).unwrap();
        assert_eq!(failed.phase(), ToolPhase::Failed);
    }

    #[test]
    fn a_description_becomes_the_headline_and_the_command_stays_whole() {
        let command = "cargo test --workspace\n  --locked\n  --features ui-tests";
        let row = ToolRow::from_transcript(&serde_json::json!({
            "name": "bash", "arguments": {"command": command, "description": "  Run the whole gate  "},
            "result": "ok", "is_error": false
        }))
        .unwrap();
        assert_eq!(row.headline.as_deref(), Some("Run the whole gate"));
        assert_eq!(row.arg, command);
        assert_eq!(row_object(&row), "Run the whole gate");
        assert_eq!(object_short(&row), "Run the whole gate");
        assert_eq!(row.result.as_deref(), Some("ok"));
        assert_eq!(row_verb(&row), "Bash", "a described command is led by the tool's name, as the trace rows are");
    }

    #[test]
    fn an_open_tasks_brief_is_not_its_headline_the_title_is_its_object() {
        let brief = "Make the rail sort its rows by the task's age, newest first, and say so in one line.";
        let args = serde_json::json!({"title": "Sort the rail", "description": brief, "workflow": "verify.sh"});
        let live = ToolRow::from_arguments("open_task", Some(&args), 0).with_headline(Some(brief.to_owned()));
        assert_eq!((live.headline.as_deref(), live.arg.as_str(), row_object(&live).as_str()), (None, "Sort the rail", "Sort the rail"), "the brief is the task's, not a description of the call; the title is the object");
        assert_eq!(row_verb(&live), "Opened");
        let bare = ToolRow::start("open_task", "Sort the rail", 0).with_headline(Some(brief.to_owned()));
        assert_eq!(bare.headline, None, "an event's description is not a headline for a tool whose description says something else");
        let stored = ToolRow::from_transcript(&serde_json::json!({
            "name": "open_task", "arguments": args, "result": r#"{"id": "t-running", "title": "Sort the rail"}"#, "is_error": false
        }))
        .unwrap();
        assert_eq!(stored.headline, None);
        assert_eq!(opened_task(&stored).map(|o| o.title).as_deref(), Some("Sort the rail"));
    }

    #[test]
    fn without_a_description_the_row_keeps_todays_object() {
        let run = ToolRow::from_transcript(&serde_json::json!({
            "name": "bash", "arguments": {"command": "sqlite3 -readonly db.sqlite .schema\n  | head -5"}, "result": "", "is_error": false
        }))
        .unwrap();
        assert_eq!(run.headline, None);
        assert_eq!(run.arg, "sqlite3 -readonly db.sqlite .schema\n  | head -5");
        assert_eq!(row_object(&run), "sqlite3 -readonly db.sqlite .schema", "the object is the command's first line, the whole command waits for the click");
        assert_eq!(row_verb(&run), "Ran");
        let read = ToolRow::from_transcript(&serde_json::json!({ "name": "read", "arguments": {"path": "/p/src/ui/chat.rs"}, "result": "", "is_error": false })).unwrap();
        assert_eq!(row_object(&read), "/p/src/ui/chat.rs");
        assert_eq!(object_short(&read), "chat.rs");
        assert_eq!(row_verb(&read), "Read");
        let search = ToolRow::from_transcript(&serde_json::json!({ "name": "grep", "arguments": {"pattern": "tool_row"}, "result": "", "is_error": false })).unwrap();
        assert_eq!(row_object(&search), "\"tool_row\"");
        let blank = ToolRow::from_transcript(&serde_json::json!({ "name": "bash", "arguments": {"command": "ls", "description": "   "}, "result": "", "is_error": false })).unwrap();
        assert_eq!(blank.headline, None);
        assert_eq!(row_object(&blank), "ls");
    }

    #[test]
    fn a_live_start_event_draws_the_row_the_transcript_would() {
        let args = serde_json::json!({"command": "ls -la /tmp\n  | wc -l", "description": "Count the temp files"});
        let live = ToolRow::from_arguments("bash", Some(&args), 1_000).with_headline(None);
        let stored = ToolRow::from_transcript(&serde_json::json!({ "name": "bash", "arguments": args, "result": "42", "is_error": false })).unwrap();
        assert_eq!(live.headline, stored.headline);
        assert_eq!(live.arg, stored.arg);
        assert_eq!(row_object(&live), "Count the temp files");
        let bare = ToolRow::from_arguments("bash", None, 0).with_headline(Some("   ".to_owned()));
        assert_eq!((bare.headline.as_deref(), bare.arg.as_str()), (None, ""));
        let described = ToolRow::from_arguments("bash", None, 0).with_headline(Some(" only a description ".to_owned()));
        assert_eq!(described.headline.as_deref(), Some("only a description"));
        let other = ToolRow::from_arguments("job 7", None, 0);
        assert_eq!((other.headline.as_deref(), other.arg.as_str()), (None, ""));
    }

    #[test]
    fn a_context_edits_reason_is_its_headline() {
        let row = ToolRow::from_transcript(&serde_json::json!({
            "name": "context_edit", "arguments": {"reason": "drop the build log"}, "result": "cut 2 entries", "is_error": false
        }))
        .unwrap();
        assert_eq!(row.headline.as_deref(), Some("drop the build log"));
        assert_eq!(row_object(&row), "drop the build log");
        assert_eq!(row_verb(&row), "Context edited");
    }

    #[test]
    fn a_group_of_described_calls_lists_the_descriptions() {
        let run = |description: &str| {
            let mut row = ToolRow::from_arguments("bash", Some(&serde_json::json!({ "command": format!("echo {description}"), "description": description })), 0);
            row.finish("ok", 2_000);
            row
        };
        let parts = vec![AssistantPart::Tool(run("List the probes")), AssistantPart::Tool(run("Count the tests"))];
        assert_eq!(tool_groups(&parts).remove(0).objects_line(), "List the probes · Count the tests");
    }

    #[test]
    fn a_transcripts_is_error_verdict_beats_the_results_words() {
        // A successful command that prints an `error:` line is still done: the transcript says so.
        let ok = ToolRow::from_transcript(&serde_json::json!({
            "name": "bash", "arguments": {"command": "grep error app.log"},
            "result": "error: 0 matches", "is_error": false
        })).unwrap();
        assert_eq!(ok.phase(), ToolPhase::Done);
        assert_eq!(ok.result_collapsed(), "error: 0 matches");

        // A failed call whose text does not read like an error is still failed.
        let bad = ToolRow::from_transcript(&serde_json::json!({
            "name": "bash", "arguments": {"command": "run.sh"}, "result": "gave up", "is_error": true
        })).unwrap();
        assert_eq!(bad.phase(), ToolPhase::Failed);
        assert!(bad.result_collapsed().starts_with("error: "), "{}", bad.result_collapsed());
        assert!(!bad.expanded, "a failed call read back from the transcript is folded like any other");

        // An older transcript with no verdict keeps the reading of the first line.
        let old = ToolRow::from_transcript(&serde_json::json!({
            "name": "bash", "arguments": {"command": "x"}, "result": "error: nope"
        })).unwrap();
        assert_eq!(old.phase(), ToolPhase::Failed);
        assert!(!old.expanded, "…and one whose failure is only read from its result too");
    }

    #[test]
    fn finished_calls_fold_into_one_summary_and_a_failure_shows_on_it() {
        let mut a = ToolRow::start("bash", "one", 0);
        a.finish("ok", 4_000);
        let mut b = ToolRow::start("read", "two", 4_000);
        b.finish("ok", 8_000);
        let mut c = ToolRow::start("edit", "three", 8_000);
        c.finish("error: nope", 12_000);
        let parts = vec![AssistantPart::Text("start".into()), AssistantPart::Tool(a), AssistantPart::Tool(b), AssistantPart::Tool(c), AssistantPart::Text("end".into())];
        let groups = tool_groups(&parts);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].first_part, 1);
        assert_eq!(groups[0].end_part, 4);
        assert_eq!(groups[0].first_tool, 0);
        assert_eq!(groups[0].count, 3);
        assert_eq!(groups[0].failed, 1);
        assert_eq!(groups[0].failed_names, vec!["edit".to_owned()]);
        assert_eq!(groups[0].summary(), "Ran 1 command, read 1 file, edited 1 file · 1 failed: edit");
        assert_eq!(tool_groups(&parts[..3])[0].summary(), "Ran 1 command, read 1 file");
        assert_eq!(groups[0].objects_line(), "one · two · three");
    }

    #[test]
    fn a_group_says_what_happened_and_names_its_objects() {
        let reads = ["task_tab.rs", "kit.rs", "chat.rs"].map(|p| {
            let mut row = ToolRow::start("read", p, 0);
            row.finish("ok", 0);
            row
        });
        let parts: Vec<AssistantPart> = reads.into_iter().map(AssistantPart::Tool).collect();
        let group = tool_groups(&parts).remove(0);
        assert_eq!(group.words(), ("Read".to_owned(), "3 files".to_owned()));
        assert_eq!(group.summary(), "Read 3 files");
        assert_eq!(group.objects_line(), "task_tab.rs · kit.rs · chat.rs");

        let run = |cmd: &str| {
            let mut row = ToolRow::start("bash", cmd, 0);
            row.finish("ok", 2_000);
            row
        };
        let parts = vec![AssistantPart::Tool(run("cargo test")), AssistantPart::Tool(run("git log"))];
        assert_eq!(tool_groups(&parts).remove(0).summary(), "Ran 2 commands");

        let edit = |path: &str, result: &str| {
            let mut row = ToolRow::start("edit", path, 0);
            row.finish(result, 2_000);
            row
        };
        let parts = vec![AssistantPart::Tool(edit("a.rs", "a.rs: +10 −3")), AssistantPart::Tool(edit("b.rs", "b.rs: +8 −1"))];
        assert_eq!(tool_groups(&parts).remove(0).summary(), "Edited 2 files · +18 −4");

        let parts = vec![
            AssistantPart::Tool({ let mut r = ToolRow::start("read", "a.rs", 0); r.finish("ok", 0); r }),
            AssistantPart::Tool({ let mut r = ToolRow::start("read", "b.rs", 0); r.finish("ok", 0); r }),
            AssistantPart::Tool({ let mut r = ToolRow::start("bash", "cargo test", 0); r.finish("ok", 6_000); r }),
        ];
        assert_eq!(tool_groups(&parts).remove(0).summary(), "Read 2 files, ran 1 command");

        let mut search = ToolRow::start("grep", "verdict_band", 0);
        search.finish("4 hits", 100);
        let parts = vec![AssistantPart::Tool(search), AssistantPart::Tool({ let mut r = ToolRow::start("grep", "other", 0); r.finish("1 hit", 0); r })];
        assert_eq!(tool_groups(&parts).remove(0).summary(), "Searched \"verdict_band\" · 5 hits");
        assert_eq!(change_counts("+18 −4"), Some((18, 4)));
        assert_eq!(change_counts("18 insertions(+), 4 deletions(-)"), Some((18, 4)));
        assert_eq!(search_hits("4 hits"), 4);
        assert_eq!(search_hits("no matches"), 0);
    }

    #[test]
    fn a_failed_row_keeps_its_error_line_first_and_a_long_result_stops_at_three_lines() {
        let mut row = ToolRow::start("bash", "python3 calc.py", 0);
        row.finish("Traceback (most recent call last):\n  File \"calc.py\", line 3, in <module>\n    calc.mean([])\nValueError: empty\nmore", 10);
        assert!(row.failed);
        let collapsed = row.result_collapsed();
        assert!(collapsed.starts_with("Traceback (most recent call last):"), "{collapsed}");
        assert_eq!(collapsed.lines().count(), 3, "the collapsed row stops at three lines: {collapsed}");
        assert!(!collapsed.contains("ValueError"), "and the rest waits for the expanded row: {collapsed}");
        assert_eq!(row.result_overflow(RESULT_LINES), 2);
        assert!(!row.expanded, "a failure stays folded until the reader clicks the row");
        assert!(row.result_code_like(), "a traceback is drawn in monospace");

        let mut failed = ToolRow::start("read", "missing.rs", 0);
        failed.finish("the path is outside the workspace", 10);
        failed.failed = true;
        assert_eq!(failed.result_collapsed(), "error: the path is outside the workspace", "a failed result names the failure, never a bare error");

        let mut long = ToolRow::start("bash", "seq 9", 0);
        long.finish("one\ntwo\nthree\nfour\nfive\nsix", 10);
        assert_eq!(long.result_collapsed(), "one\ntwo\nthree");
        assert_eq!(long.result_overflow(RESULT_LINES), 3);
        assert!(!long.result_code_like(), "plain output stays in the normal face");
    }

    #[test]
    fn a_group_names_its_failed_tool_and_draws_the_failure_first() {
        let mut ok = ToolRow::start("read", "a.rs", 0);
        ok.finish("a.rs:1: fine", 1_000);
        let mut bad = ToolRow::start("bash", "cargo test", 1_000);
        bad.finish("exit code: 1\nerror: test failed", 2_000);
        let mut last = ToolRow::start("edit", "b.rs", 2_000);
        last.finish("b.rs:2: fine", 3_000);
        let parts = vec![AssistantPart::Tool(ok), AssistantPart::Tool(bad), AssistantPart::Tool(last)];
        let mut groups = tool_groups(&parts);
        let group = groups.remove(0);
        assert_eq!(group.failed, 1);
        assert_eq!(group.failed_names, vec!["bash".to_owned()]);
        assert!(group.summary().contains("1 failed: bash"), "{}", group.summary());
        assert_eq!(group_rows(&parts, &group), vec![(1, 1), (0, 0), (2, 2)], "the failed call comes first, the rest keep their order");
    }

    #[test]
    fn an_open_task_is_its_own_row_and_never_folds() {
        let mut open = ToolRow::start("open_task", "Ship the divider", 0);
        open.finish(r#"{"id": "t-1", "title": "Ship the divider", "state": "running"}"#, 0);
        let mut read = ToolRow::start("read", "a.rs", 0);
        read.finish("ok", 0);
        let parts = vec![AssistantPart::Tool(read), AssistantPart::Tool(open)];
        assert!(tool_groups(&parts).is_empty(), "an opened task breaks the run");
        let tool = parts.iter().filter_map(|p| match p { AssistantPart::Tool(t) => Some(t), _ => None }).find(|t| is_open_row(t)).unwrap();
        let opened = opened_task(tool).unwrap();
        assert_eq!(opened.id, "t-1");
        assert_eq!(opened.title, "Ship the divider");
    }

    #[test]
    fn a_single_finished_call_stays_a_row_and_a_running_one_splits_the_run() {
        let mut a = ToolRow::start("bash", "one", 0);
        a.finish("ok", 1_000);
        let running = ToolRow::start("bash", "now", 1_000);
        let parts = vec![AssistantPart::Tool(a.clone()), AssistantPart::Tool(running)];
        assert_eq!(tool_groups(&parts), vec![], "one finished call is not a group; the running one is shown alone");
        let mut b = ToolRow::start("read", "two", 2_000);
        b.finish("ok", 3_000);
        let parts = vec![AssistantPart::Tool(a.clone()), AssistantPart::Tool(b.clone()), AssistantPart::Text("answer".into())];
        assert_eq!(tool_groups(&parts)[0].count, 2, "two consecutive finished calls fold");
        let parts = vec![AssistantPart::Tool(a), AssistantPart::Text("between".into()), AssistantPart::Tool(b)];
        assert!(tool_groups(&parts).is_empty(), "text between calls breaks the run");
    }
}
