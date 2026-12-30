//! A running round as the screens say it. The task view's `live` carries facts — which tool
//! call is running and since when, how many calls and tokens so far, which files the round
//! touched, where the run is on its timeline — and every word is made here from the string
//! table, so the verdict band, the rail's row and the "Changes so far" list agree.
//!
//! Times count on between two reads: the view says how long the round had run when the
//! server read it, and the window's clock adds the time since the row arrived, so a figure
//! never jumps back when a new row lands.

use crate::model::{LiveRound, LiveStep, LiveTool};
use crate::strings;
use crate::toolrow::truncate;

/// How often the window asks the control plane for news while nothing else wakes it, in
/// milliseconds: at rest, and while a task's round runs (the live view is a read of the
/// round's files; five seconds is often enough to follow a step, and no animation needs more).
pub const REFRESH_EVERY_MS: u64 = 12_000;
pub const LIVE_EVERY_MS: u64 = 5_000;

/// The refresh interval for a state: the live one while any of its tasks is working, the
/// resting one otherwise.
pub fn refresh_every_ms(state: &crate::state::AppState) -> u64 {
    let shown = state
        .shown_task()
        .and_then(|id| state.task(&id))
        .is_some_and(|t| t.outcome() == crate::model::Outcome::Working);
    let rail = state.rail == crate::state::RailTab::Tasks
        && state.tasks.values().flatten().any(|t| t.outcome() == crate::model::Outcome::Working);
    if shown || rail { LIVE_EVERY_MS } else { REFRESH_EVERY_MS }
}

/// How much of a command the step in words keeps: enough to know what runs, not a script.
pub const COMMAND_CHARS: usize = 48;
/// The same on the rail's narrow row.
pub const COMMAND_CHARS_SHORT: usize = 28;

/// The step in words as a full line says it: `editing ui/src/ui/chat.rs`, `running cargo
/// test`, `searching for rpi frames`, or `thinking` / `writing` while the model works.
pub fn step_words(step: &LiveStep) -> String {
    match step.tool.as_ref() {
        Some(tool) => tool_words(tool, false),
        None => phase_words(&step.phase),
    }
}

/// The step in words as the rail's row says it, under the title: the file by its name
/// (`editing chat.rs`), a command shorter still.
pub fn step_words_short(step: &LiveStep) -> String {
    match step.tool.as_ref() {
        Some(tool) => tool_words(tool, true),
        None => phase_words(&step.phase),
    }
}

/// The number of the step as the band says it: `step 42`.
pub fn step_number(n: u64) -> String {
    strings::tf("live.step", &[("n", &n.to_string())])
}

/// `1.4M tokens`: the model's tokens as one figure.
pub fn tokens_words(tokens: u64) -> String {
    strings::tf("live.tokens", &[("n", &strings::big(tokens))])
}

/// What the model is doing when no tool runs.
pub fn phase_words(phase: &str) -> String {
    match phase {
        "writing" => strings::t("live.writing_text").to_owned(),
        _ => strings::t("live.thinking").to_owned(),
    }
}

/// The text of an argument, when it has any.
fn text<'a>(v: &'a Option<String>) -> Option<&'a str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn tool_words(tool: &LiveTool, short: bool) -> String {
    let file = |v: &Option<String>| text(v).map(|p| if short { file_name(p).to_owned() } else { p.to_owned() });
    match tool.name.as_str() {
        "edit" => file(&tool.path).map(|p| strings::tf("live.editing", &[("path", &p)])).unwrap_or_else(|| strings::t("live.editing_file").to_owned()),
        "write" => file(&tool.path).map(|p| strings::tf("live.writing_file", &[("path", &p)])).unwrap_or_else(|| strings::t("live.writing_file_plain").to_owned()),
        "read" => file(&tool.path).map(|p| strings::tf("live.reading", &[("path", &p)])).unwrap_or_else(|| strings::t("live.reading_file").to_owned()),
        "bash" => command_head(tool.command.as_deref(), tool.description.as_deref(), if short { COMMAND_CHARS_SHORT } else { COMMAND_CHARS })
            .map(|what| strings::tf("live.running", &[("what", &what)]))
            .unwrap_or_else(|| strings::t("live.running_command").to_owned()),
        "web_search" => text(&tool.query).map(|q| strings::tf("live.searching", &[("query", &truncate(q, COMMAND_CHARS))])).unwrap_or_else(|| strings::t("live.searching_web").to_owned()),
        "web_fetch" => text(&tool.url).map(|u| strings::tf("live.fetching", &[("url", &truncate(u, COMMAND_CHARS))])).unwrap_or_else(|| strings::t("live.fetching_page").to_owned()),
        // The report tool of a round: the developer's (`final_report`) and the reviewer's
        // (`review_report`) alike.
        "final_report" | "review_report" => strings::t("live.reporting").to_owned(),
        name => strings::tf("live.tool", &[("name", name)]),
    }
}

/// What a bash call runs, in a few words: the command's own head — past a `cd … &&`, up to
/// the first pipe, redirect or chained command — and failing that the description the model
/// gave it. A heredoc or a script is cut where it stops being a name.
pub fn command_head(command: Option<&str>, description: Option<&str>, chars: usize) -> Option<String> {
    let mut head = String::new();
    if let Some(c) = command.map(str::trim).filter(|c| !c.is_empty()) {
        let first = c.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        let mut rest = first;
        // `cd somewhere && …` says where, not what.
        while let Some(tail) = rest.strip_prefix("cd ").and_then(|t| t.find("&&").map(|i| (&t[i + 2..]).trim_start()).or_else(|| t.find(';').map(|i| (&t[i + 1..]).trim_start()))) {
            rest = tail;
        }
        let cut = [" && ", "; ", " |", "| ", " >", " >>", " <<", " #"].iter().filter_map(|m| rest.find(m)).min().unwrap_or(rest.len());
        head = rest[..cut].split_whitespace().collect::<Vec<_>>().join(" ");
    }
    if head.is_empty() {
        head = description.map(str::trim).filter(|d| !d.is_empty()).map(|d| d.lines().next().unwrap_or("").trim().to_owned()).unwrap_or_default();
    }
    (!head.is_empty()).then(|| truncate(&head, chars))
}

/// The last component of a path, as the rail's narrow row says a file.
pub fn file_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// The seconds between a row's arrival and now: what the window's clock adds to the figures
/// the server read. A row that did not come from the server (a fixture built in memory)
/// adds nothing.
fn since(read_at_ms: i64, now_ms: i64) -> f64 {
    if read_at_ms > 0 { ((now_ms - read_at_ms).max(0) as f64) / 1000.0 } else { 0.0 }
}

/// How long the round has run at `now_ms`.
pub fn elapsed_s(live: &LiveRound, read_at_ms: i64, now_ms: i64) -> f64 {
    live.elapsed_s + since(read_at_ms, now_ms)
}

/// How long the current step has been going at `now_ms`: the tool call's time, or the
/// model's thinking so far.
pub fn step_for_s(live: &LiveRound, read_at_ms: i64, now_ms: i64) -> f64 {
    live.step.for_s + since(read_at_ms, now_ms)
}

/// The round's calls, as the Steps pane's header says them: `Round 1 · 13 model calls ·
/// 17 tool calls`. The step's own time is a figure of its own (the pane's ticker), said
/// beside this line rather than inside it, so the header never grows and shrinks as the
/// step changes.
pub fn round_calls(live: &LiveRound) -> String {
    let round = if live.kind == "review" { strings::tf("live.review_round", &[("n", &live.round.max(1).to_string())]) } else { strings::tf("live.round", &[("n", &live.round.max(1).to_string())]) };
    let calls = strings::count("live.model_calls", live.model_calls, "model call", "model calls");
    let tools = strings::count("live.tool_calls", live.tool_calls, "tool call", "tool calls");
    [round, calls, tools].join(" · ")
}

pub fn step_elapsed_words(live: &LiveRound, read_at_ms: i64, now_ms: i64) -> String {
    strings::tf("live.this_step", &[("time", &strings::duration(step_for_s(live, read_at_ms, now_ms)))])
}

/// The letter a touched file's row shows for its status: `A`, `M`, `D` or `R`.
pub fn status_letter(status: &str) -> &'static str {
    match status {
        "added" => "A",
        "deleted" => "D",
        "renamed" => "R",
        _ => "M",
    }
}

/// The string-table id of a timeline stage's name, by the id the live view carries: the
/// Steps fold's own (`crate::timeline::Step::label`).
pub fn stage_label(id: &str) -> &'static str {
    match id {
        "worked" => "step.timeline.worked",
        "checks" => "step.timeline.checks",
        "review" => "step.timeline.review",
        "approval" => "step.timeline.approval",
        "land" => "step.timeline.land",
        _ => "step.timeline.history",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LiveTokens;

    /// A tool call with the arguments the test names.
    fn tool(name: &str, args: serde_json::Value) -> LiveTool {
        let mut v = serde_json::json!({ "name": name });
        for (k, x) in args.as_object().cloned().unwrap_or_default() {
            v[k] = x;
        }
        serde_json::from_value(v).unwrap()
    }

    /// Two figures are the same to within a millisecond's worth of rounding.
    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    fn step(phase: &str, n: u64, for_s: f64, tool: Option<LiveTool>) -> LiveStep {
        LiveStep { number: n, phase: phase.into(), for_s, tool }
    }

    #[test]
    fn the_step_in_words_names_the_tool_and_its_object() {
        assert_eq!(step_words(&step("tool", 42, 12.0, Some(tool("edit", serde_json::json!({"path": "ui/src/ui/chat.rs"}))))), "editing ui/src/ui/chat.rs");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("write", serde_json::json!({"path": "src/new.rs"}))))), "writing src/new.rs");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("read", serde_json::json!({"path": "README.md"}))))), "reading README.md");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("bash", serde_json::json!({"command": "cd /w/repo && cargo test --workspace --locked 2>&1 | tail -5", "description": "Run the tests"}))))), "running cargo test --workspace --locked 2>&1", "the command's head, past the cd, up to the pipe");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("bash", serde_json::json!({"command": "cd /w && git log --oneline | head -20 && git status"}))))), "running git log --oneline");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("bash", serde_json::json!({"command": "python3 - <<'EOF'\nprint(1)\nEOF", "description": "Compute the rows"}))))), "running python3 -", "a heredoc is cut where the script starts");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("bash", serde_json::json!({"command": " | xargs", "description": "List the files"}))))), "running List the files", "a command with no head of its own says what the model called it");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("bash", serde_json::json!({}))))), "running a command");
        let long = step_words(&step("tool", 1, 0.0, Some(tool("bash", serde_json::json!({"command": format!("echo {}", "x".repeat(80))})))));
        assert!(long.starts_with("running echo xxx") && long.ends_with('…') && long.chars().count() == "running ".chars().count() + COMMAND_CHARS, "a long head is cut with an ellipsis: {long}");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("web_search", serde_json::json!({"query": "rpi frames progress sidecar"}))))), "searching for rpi frames progress sidecar");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("web_fetch", serde_json::json!({"url": "https://example.org/a"}))))), "fetching https://example.org/a");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("final_report", serde_json::json!({}))))), "handing in its report");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("review_report", serde_json::json!({}))))), "handing in its report", "the reviewer's report tool is said the same way");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("mcp_tool", serde_json::json!({}))))), "running mcp_tool", "a tool nobody named is said by name");
        assert_eq!(step_words(&step("tool", 1, 0.0, Some(tool("edit", serde_json::json!({"path": "  "}))))), "editing a file", "a blank path is no path");
        assert_eq!(step_words(&step("thinking", 43, 3.0, None)), "thinking");
        assert_eq!(step_words(&step("writing", 44, 3.0, None)), "writing");
    }

    #[test]
    fn the_rail_says_the_file_by_its_name_and_a_command_shorter() {
        assert_eq!(step_words_short(&step("tool", 1, 0.0, Some(tool("edit", serde_json::json!({"path": "ui/src/ui/chat.rs"}))))), "editing chat.rs");
        assert_eq!(step_words_short(&step("tool", 1, 0.0, Some(tool("write", serde_json::json!({"path": "src/dir/"}))))), "writing dir");
        assert_eq!(step_words_short(&step("tool", 1, 0.0, Some(tool("bash", serde_json::json!({"command": "cargo test --workspace --locked --features ui-tests"}))))), "running cargo test --workspace --lo…");
        assert_eq!(step_words_short(&step("thinking", 1, 0.0, None)), "thinking");
        assert_eq!(file_name("a/b/c.rs"), "c.rs");
        assert_eq!(file_name("c.rs"), "c.rs");
    }

    #[test]
    fn the_figures_count_on_between_two_reads() {
        let live = LiveRound { kind: "agent".into(), round: 1, elapsed_s: 754.0, model_calls: 13, tool_calls: 17, step: step("tool", 14, 12.4, Some(tool("edit", serde_json::json!({"path": "a.rs"})))), tokens: LiveTokens { input: 1_380_000, output: 41_000, cached: 1_290_000 }, ..Default::default() };
        assert!(close(elapsed_s(&live, 1_000, 6_000), 759.0), "five seconds after the row arrived");
        assert!(close(elapsed_s(&live, 1_000, 500), 754.0), "a clock that went back adds nothing");
        assert!(close(elapsed_s(&live, 0, 6_000), 754.0), "a row not read from the server counts no further");
        assert!(close(step_for_s(&live, 1_000, 16_000), 27.4));
        assert_eq!(round_calls(&live), "Round 1 · 13 model calls · 17 tool calls");
        assert_eq!(step_elapsed_words(&live, 1_000, 6_000), "on this step for 17 s");
        assert_eq!(round_calls(&LiveRound { kind: "review".into(), round: 2, model_calls: 1, tool_calls: 0, ..live.clone() }), "Review round 2 · 1 model call · 0 tool calls");
        assert_eq!(step_number(42), "step 42");
        assert_eq!(tokens_words(1_421_000), "1.42M tokens");
        assert_eq!(tokens_words(980), "980 tokens");
    }

    #[test]
    fn a_touched_file_has_a_letter_and_a_timeline_stage_its_name() {
        assert_eq!((status_letter("added"), status_letter("modified"), status_letter("deleted"), status_letter("renamed"), status_letter("")), ("A", "M", "D", "R", "M"));
        assert_eq!(stage_label("worked"), "step.timeline.worked");
        assert_eq!(stage_label("history"), "step.timeline.history");
        assert_eq!(stage_label("else"), "step.timeline.history", "a stage the view does not name reads as the last one; the view drops it first");
    }

    #[test]
    fn the_window_polls_faster_while_a_round_runs() {
        use crate::model::Outcome;
        use crate::state::AppState;
        let t = |id: &str, state: &str, close: Option<&str>| crate::model::Task { id: id.into(), state: state.into(), close_state: close.map(str::to_owned), ..Default::default() };
        let mut s = AppState::default();
        assert_eq!(refresh_every_ms(&s), REFRESH_EVERY_MS);
        s.tasks.insert("p".into(), vec![t("w", "awaiting_ruling", None), t("d", "closed", Some("completed"))]);
        assert_eq!(refresh_every_ms(&s), REFRESH_EVERY_MS, "a task waiting for the person needs no live view");
        s.tasks.insert("q".into(), vec![t("r", "running", None)]);
        assert_eq!(refresh_every_ms(&s), LIVE_EVERY_MS, "a running round in any project");
        s.tasks.insert("q".into(), vec![t("v", "verifying", None)]);
        assert_eq!(refresh_every_ms(&s), LIVE_EVERY_MS, "a run between rounds still moves");
        assert_eq!(t("r", "running", None).outcome(), Outcome::Working);

        let mut s = AppState::default();
        s.projects = vec![crate::model::Project { id: "p".into(), ..Default::default() }];
        s.selected = Some("p".into());
        s.rail = crate::state::RailTab::Files;
        s.tasks.insert("p".into(), vec![t("r", "running", None)]);
        assert_eq!(refresh_every_ms(&s), REFRESH_EVERY_MS, "a running round no screen shows needs no live view");
        s.open_tab("p", crate::state::CentreTab::Task("r".into()));
        s.task_tabs.insert("r".into(), crate::state::TaskTab { detail: Some(crate::model::TaskDetail { task: t("r", "running", None), ..Default::default() }), ..Default::default() });
        assert_eq!(refresh_every_ms(&s), LIVE_EVERY_MS, "the task on screen is running: its view follows it");
        s.task_tabs.insert("r".into(), crate::state::TaskTab { detail: Some(crate::model::TaskDetail { task: t("r", "closed", Some("completed")), ..Default::default() }), ..Default::default() });
        assert_eq!(refresh_every_ms(&s), REFRESH_EVERY_MS, "…and once it is done nothing on screen moves");
        s.rail = crate::state::RailTab::Tasks;
        s.tasks.insert("p".into(), vec![t("r", "running", None)]);
        assert_eq!(refresh_every_ms(&s), LIVE_EVERY_MS, "the rail's own row counts its round on: the list is read faster");
    }

    #[test]
    fn the_live_field_is_read_when_the_server_sends_it_and_absent_when_it_does_not() {
        let row: crate::model::Task = serde_json::from_value(serde_json::json!({
            "id": "t", "title": "t", "state": "running",
            "live": {"kind": "agent", "round": 1, "elapsed_s": 754.25, "model": "glm-5.4", "model_calls": 13, "tool_calls": 17,
                     "tokens": {"input": 1380000, "output": 41000, "cached": 1290000},
                     "step": {"number": 14, "phase": "tool", "for_s": 12.4, "tool": {"name": "edit", "path": "ui/src/ui/chat.rs"}},
                     "files": [{"repo": "app", "additions": 130, "deletions": 43, "files": [{"path": "src/rail.rs", "status": "modified", "additions": 10, "deletions": 3}]}],
                     "timeline": [{"id": "worked", "status": "current", "elapsed_s": 754.25}, {"id": "checks", "status": "pending"}]}
        })).unwrap();
        let live = row.live.as_ref().expect("the view carries the round");
        assert_eq!((live.kind.as_str(), live.round, live.model.as_deref()), ("agent", 1, Some("glm-5.4")));
        assert_eq!((live.model_calls, live.tool_calls), (13, 17));
        assert_eq!(live.tokens.input, 1_380_000);
        assert_eq!(live.step.tool.as_ref().and_then(|t| t.path.as_deref()), Some("ui/src/ui/chat.rs"));
        assert_eq!(live.files[0].files[0].additions, Some(10));
        assert_eq!((live.timeline[0].id.as_str(), live.timeline[0].status.as_str()), ("worked", "current"));
        assert_eq!(row.live_at_ms, 0, "the clock is the window's to set");
        let old: crate::model::Task = serde_json::from_value(serde_json::json!({"id": "t", "state": "running"})).unwrap();
        assert!(old.live.is_none(), "an older control plane sends no live state, and nothing breaks");
    }
}
