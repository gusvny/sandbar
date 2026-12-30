//! The Cost strip of a task tab, as plain decisions: how long the task took in total and
//! by the parts a person cares about, and what the model consumed. Everything is derived
//! from the task's activity rows and its timestamps; what the rows do not provide is
//! `None`, shown as a dash, never a zero that means "unknown".

use chrono::DateTime;
use serde_json::Value;

use crate::model::{Activity, Task};

/// One part of the time, in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    /// From the task's creation to its close (or to now while it runs).
    pub total: Option<f64>,
    /// The agent's rounds: the `agent` rows' elapsed, summed.
    pub agent: Option<f64>,
    /// The verification steps' elapsed, summed.
    pub checks: Option<f64>,
    /// From the moment an approval step opened to the moment it was decided (or to now),
    /// summed over the approval rows that let it be computed.
    pub waiting: Option<f64>,
    /// The `land` rows' elapsed, summed.
    pub landing: Option<f64>,
}

/// What the model consumed over the agent's rounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// The agent rounds that carried usage.
    pub rounds: usize,
    pub input: Option<u64>,
    pub output: Option<u64>,
    /// The cached tokens summed over the rounds, behind `cached_pct` (kept so a round still
    /// running can be added to the finished ones without rounding twice).
    pub cached: u64,
    /// The cached share of the input, as a percentage 0–100.
    pub cached_pct: Option<u64>,
    pub turns: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cost {
    pub parts: Parts,
    pub model: Model,
}

fn ms(iso: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(iso).ok().map(|t| t.timestamp_millis())
}

/// The moment an activity row ended: its start plus its elapsed, when both are there.
fn end_ms(a: &Activity) -> Option<i64> {
    Some(ms(&a.started_at)? + (a.elapsed_s? * 1000.0) as i64)
}

/// The task's close time: the `close` row's start when there is one; else `None` (open).
pub fn close_ms(task: &Task, rows: &[Activity]) -> Option<i64> {
    let _ = task;
    rows.iter().find(|a| a.kind == "close").and_then(|a| ms(&a.started_at))
}

/// Sum of the elapsed of the rows of a step; `None` when none of them carries it.
fn sum_elapsed<'a>(rows: impl Iterator<Item = &'a Activity>) -> Option<f64> {
    let mut sum = 0.0;
    let mut any = false;
    for a in rows {
        if let Some(e) = a.elapsed_s {
            sum += e.max(0.0);
            any = true;
        }
    }
    any.then_some(sum)
}

/// The time the person waited on approvals. Each approval row that carries a decision
/// (`status`) counts from the moment the step before it ended to the row's own start
/// (the decision); the approval row still open counts to `now_ms`. A row that cannot
/// find the end of a step before it is skipped rather than guessed.
fn waiting_s(rows: &[Activity], now_ms: i64) -> Option<f64> {
    let mut sum = 0.0;
    let mut any = false;
    for (i, a) in rows.iter().enumerate() {
        if a.kind != "approval" {
            continue;
        }
        let Some(start) = ms(&a.started_at) else { continue };
        let decided = a.status.as_deref().is_some_and(|s| !s.is_empty());
        let Some(prev_end) = rows[..i].iter().filter_map(end_ms).max() else { continue };
        let until = if decided { start } else { now_ms };
        let secs = (until - prev_end) as f64 / 1000.0;
        if secs >= 0.0 {
            sum += secs;
            any = true;
        }
    }
    any.then_some(sum)
}

/// The cost of a task from its activity rows. `now_ms` is "now" for a task still open.
pub fn of(task: &Task, rows: &[Activity], now_ms: i64) -> Cost {
    let created = ms(&task.created_at);
    let total = created.map(|c| {
        let end = close_ms(task, rows).unwrap_or(now_ms);
        ((end - c).max(0) as f64) / 1000.0
    });
    let parts = Parts {
        total,
        agent: sum_elapsed(rows.iter().filter(|a| a.kind == "agent")),
        checks: sum_elapsed(rows.iter().filter(|a| a.step() == "verify")),
        waiting: waiting_s(rows, now_ms),
        landing: sum_elapsed(rows.iter().filter(|a| a.kind == "land")),
    };
    let mut model = Model { rounds: 0, input: None, output: None, cached: 0, cached_pct: None, turns: None };
    let (mut input, mut output, mut turns) = (0u64, 0u64, 0u64);
    for a in rows.iter().filter(|a| a.kind == "agent") {
        let Some(v) = a.tokens.as_ref() else { continue };
        let (Some(i), Some(o)) = (v.get("input").and_then(Value::as_u64), v.get("output").and_then(Value::as_u64)) else { continue };
        input += i;
        output += o;
        model.cached += v.get("cached").and_then(Value::as_u64).unwrap_or(0);
        if let Some(t) = a.turns.and_then(|t| u64::try_from(t).ok()) {
            turns += t;
            model.turns = Some(turns);
        }
        model.rounds += 1;
        model.input = Some(input);
        model.output = Some(output);
    }
    model.cached_pct = share(model.cached, model.input);
    Cost { parts, model }
}

/// The cached share of an input, as a percentage 0–100; `None` without an input.
fn share(cached: u64, input: Option<u64>) -> Option<u64> {
    let i = input.filter(|i| *i > 0)?;
    Some((cached as f64 / i as f64 * 100.0).round().clamp(0.0, 100.0) as u64)
}

/// The cost with the developer round that is still running: its calls and tokens so far
/// are added to the finished rounds' and it counts as a round, so the strip counts up
/// while the round runs and settles on the figure its row will carry once it is finished.
/// Its time so far joins the agent's. A review round running changes nothing here: the strip
/// is the agent's rounds (a finished review row is not in it either), so the reviewer's
/// tokens would only make the figures fall back once its row is done; the review's own
/// calls are counted on the line under the band instead.
pub fn with_live(cost: Cost, live: Option<&crate::model::LiveRound>) -> Cost {
    let Some(live) = live.filter(|l| l.kind != "review") else { return cost };
    let mut cost = cost;
    let m = &mut cost.model;
    if live.tokens.input > 0 || live.tokens.output > 0 {
        m.input = Some(m.input.unwrap_or(0) + live.tokens.input);
        m.output = Some(m.output.unwrap_or(0) + live.tokens.output);
        m.cached += live.tokens.cached;
        m.cached_pct = share(m.cached, m.input);
    }
    m.turns = Some(m.turns.unwrap_or(0) + live.model_calls);
    m.rounds += 1;
    cost.parts.agent = Some(cost.parts.agent.unwrap_or(0.0) + live.elapsed_s);
    cost
}

/// The model the agent used: the one the session that opened the task runs, when the
/// rows let it be found (the activity rows carry no model of their own).
pub fn model_name<'a>(sessions: &'a [crate::model::Session], task_id: &str) -> Option<&'a str> {
    sessions.iter().find(|s| s.tasks_created.as_deref().is_some_and(|t| t.iter().any(|id| id == task_id))).and_then(|s| s.model.as_deref()).filter(|m| !m.trim().is_empty())
}

/// The model a task ran with: what the task view says (`model`), else what the agent
/// rows recorded in their result (the newest round), else `None` (a dash). The sessions'
/// model is not the task's: a session may switch models between tasks.
pub fn task_model<'a>(view: Option<&'a str>, rows: &'a [Activity]) -> Option<&'a str> {
    if let Some(m) = view.map(str::trim).filter(|m| !m.is_empty()) {
        return Some(m);
    }
    rows.iter().rev().filter(|a| a.kind == "agent").filter_map(|a| a.result.as_ref()).find_map(|r| r.get("model").and_then(Value::as_str)).map(str::trim).filter(|m| !m.is_empty())
}

/// The model a task ran with, the round still running included: the view's, else the newest
/// finished agent row's, else the model answering the running round's calls.
pub fn task_model_live<'a>(view: Option<&'a str>, rows: &'a [Activity], running: Option<&'a str>) -> Option<&'a str> {
    task_model(view, rows).or_else(|| running.map(str::trim).filter(|m| !m.is_empty()))
}

// ---- words ------------------------------------------------------------------

/// Seconds as the strip says them: `2 s`, `3 m 40 s`, `1 h 2 m`.
pub fn secs(s: f64) -> String {
    crate::strings::duration(s)
}

/// A duration in seconds as "m s" when under an hour: `3 m 40 s`, `2 s`.
pub fn plain_secs(s: f64) -> String {
    let s = s.max(0.0).round() as u64;
    let (m, s) = (s / 60, s % 60);
    if m > 0 {
        crate::strings::tf("cost.ms", &[("m", &m.to_string()), ("s", &s.to_string())])
    } else {
        crate::strings::tf("cost.s", &[("s", &s.to_string())])
    }
}

/// The model's tokens as one figure (input and output added); `None` until a round carried
/// usage, so a zero never stands for "unknown".
pub fn tokens_total(m: &Model) -> Option<u64> {
    match (m.input, m.output) {
        (Some(i), Some(o)) => Some(i + o),
        _ => None,
    }
}

/// The total as the strip says it: a closed task's length, or "open for 12 min" while it
/// runs; a dash when the timestamps do not allow it.
pub fn total_words(total: Option<f64>, open: bool) -> String {
    match total {
        Some(t) if open => crate::strings::tf("cost.open_for", &[("time", &plain_secs(t))]),
        Some(t) => plain_secs(t),
        None => crate::strings::t("cost.dash").to_owned(),
    }
}

/// The tokens and the cached share, as the strip says them; a dash for what is missing.
pub fn tokens_words(m: &Model) -> String {
    match (m.input, m.output) {
        (Some(i), Some(o)) => {
            let cached = m.cached_pct.map(|p| crate::strings::tf("cost.cached", &[("p", &p.to_string())])).unwrap_or_else(|| crate::strings::t("cost.dash").to_owned());
            crate::strings::tf("cost.tokens", &[("in", &crate::strings::big(i)), ("out", &crate::strings::big(o)), ("cached", &cached)])
        }
        _ => crate::strings::t("cost.tokens_none").to_owned(),
    }
}

/// The rounds the agent took, as the strip says them: `3 rounds`, or a dash when no row
/// carried usage.
pub fn rounds_words(m: &Model) -> String {
    if m.rounds == 0 {
        return crate::strings::t("cost.dash").to_owned();
    }
    crate::strings::count("n.rounds", m.rounds as u64, "round", "rounds")
}

/// The model line: the tokens and the cached share, then the rounds; a dash for what is
/// missing.
pub fn model_words(m: &Model) -> String {
    let tokens = tokens_words(m);
    if m.rounds == 0 {
        return tokens;
    }
    let rounds = rounds_words(m);
    if let Some(t) = m.turns {
        crate::strings::tf("cost.with_turns", &[("tokens", &tokens), ("rounds", &rounds), ("turns", &t.to_string())])
    } else {
        crate::strings::tf("cost.with_rounds", &[("tokens", &tokens), ("rounds", &rounds)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Approval, Task};

    fn row(kind: &str, started: &str, elapsed: Option<f64>, status: Option<&str>) -> Activity {
        Activity { id: 0, kind: kind.into(), started_at: started.into(), elapsed_s: elapsed, status: status.map(str::to_owned), ..Default::default() }
    }

    fn agent(started: &str, elapsed: f64, tokens: Value, turns: i64) -> Activity {
        Activity { id: 0, kind: "agent".into(), started_at: started.into(), elapsed_s: Some(elapsed), tokens: Some(tokens), turns: Some(turns), status: Some("done".into()), ..Default::default() }
    }

    fn task(created: &str) -> Task {
        Task { id: "t".into(), project: "p".into(), created_by: "host".into(), title: "T".into(), desc: String::new(), workflow: "w".into(), created_at: created.into(), modified_at: created.into(), close_state: None, state: "running".into(), approval: Some(Approval::default()), ..Default::default() }
    }

    const NOW: i64 = 1_700_000_000_000;

    #[test]
    fn one_round_with_every_part() {
        // created 10:00:00; agent 3 m 40 s; checks 1 m 10 s; approval decided 1 m 20 s after the checks ended; landing 2 s; closed.
        let t = task("2023-11-14T22:13:20Z");
        let rows = vec![
            agent("2023-11-14T22:13:20Z", 220.0, serde_json::json!({"input": 1_200_000, "output": 21_000, "cached": 1_150_000}), 12),
            row("verify:control-tests", "2023-11-14T22:17:00Z", Some(70.0), Some("green")),
            row("approval", "2023-11-14T22:19:30Z", Some(0.0), Some("approved")),
            row("land", "2023-11-14T22:19:30Z", Some(2.0), Some("green")),
            row("close", "2023-11-14T22:20:00Z", None, None),
        ];
        let c = of(&t, &rows, NOW);
        assert_eq!(c.parts.total, Some(400.0), "created to the close row");
        assert_eq!(c.parts.agent, Some(220.0));
        assert_eq!(c.parts.checks, Some(70.0));
        assert_eq!(c.parts.waiting, Some(80.0), "the checks ended at 22:18:10; the approval was decided at 22:19:30");
        assert_eq!(c.parts.landing, Some(2.0));
        assert_eq!(c.model.rounds, 1);
        assert_eq!(c.model.input, Some(1_200_000));
        assert_eq!(c.model.output, Some(21_000));
        assert_eq!(c.model.cached_pct, Some(96));
        assert_eq!(c.model.turns, Some(12));
        assert_eq!(model_words(&c.model), "1.20M in · 21.0k out · 96% cached · 1 round · 12 turns");
        assert_eq!(tokens_words(&c.model), "1.20M in · 21.0k out · 96% cached", "the strip's tokens part, without the rounds");
        assert_eq!(rounds_words(&c.model), "1 round");
        assert_eq!(total_words(c.parts.total, false), "6 m 40 s");
    }

    #[test]
    fn two_rounds_are_summed_and_said() {
        let t = task("2023-11-14T22:13:20Z");
        let rows = vec![
            agent("2023-11-14T22:13:20Z", 100.0, serde_json::json!({"input": 600_000, "output": 1_000, "cached": 300_000}), 4),
            row("approval", "2023-11-14T22:16:00Z", Some(0.0), Some("approved")),
            agent("2023-11-14T22:16:00Z", 50.0, serde_json::json!({"input": 400_000, "output": 3_000, "cached": 100_000}), 2),
        ];
        let c = of(&t, &rows, NOW);
        assert_eq!(c.model.rounds, 2);
        assert_eq!(c.model.input, Some(1_000_000));
        assert_eq!(c.model.output, Some(4_000));
        assert_eq!(c.model.cached_pct, Some(40), "the share of the summed input");
        assert_eq!(c.model.turns, Some(6));
        assert_eq!(c.parts.agent, Some(150.0));
        assert_eq!(model_words(&c.model), "1.00M in · 4.0k out · 40% cached · 2 rounds · 6 turns");
        assert_eq!(rounds_words(&c.model), "2 rounds");
    }

    #[test]
    fn missing_tokens_are_a_dash_not_a_zero() {
        let t = task("2023-11-14T22:13:20Z");
        let rows = vec![row("agent", "2023-11-14T22:13:20Z", Some(30.0), Some("done")), row("agent", "2023-11-14T22:14:00Z", None, Some("done"))];
        let c = of(&t, &rows, NOW);
        assert_eq!(c.model.rounds, 0);
        assert_eq!(c.model.input, None);
        assert_eq!(model_words(&c.model), "—");
        assert_eq!(tokens_words(&c.model), "—");
        assert_eq!(rounds_words(&c.model), "—", "no round carried usage: a dash, not a zero");
        assert_eq!(c.parts.agent, Some(30.0), "one row carried its elapsed");
        // Tokens without a cached count: the share is a dash, the tokens show.
        let rows = vec![agent("2023-11-14T22:13:20Z", 30.0, serde_json::json!({"input": 500, "output": 20}), 1)];
        let c = of(&t, &rows, NOW);
        assert_eq!(c.model.cached_pct, Some(0), "no cached field is a 0% share of a known input");
        let rows = vec![Activity { id: 0, kind: "agent".into(), started_at: "2023-11-14T22:13:20Z".into(), elapsed_s: Some(30.0), tokens: Some(serde_json::json!({"input": 500})), turns: Some(1), ..Default::default() }];
        assert_eq!(of(&t, &rows, NOW).model.rounds, 0, "input without output is not a usable row");
        assert_eq!(rounds_words(&of(&t, &rows, NOW).model), "—");
    }

    #[test]
    fn waiting_comes_from_the_approval_rows() {
        let t = task("2023-11-14T22:13:20Z");
        // An approval decided, then one still open: the open one counts to now.
        let rows = vec![
            row("agent", "2023-11-14T22:13:20Z", Some(60.0), Some("done")),
            row("approval", "2023-11-14T22:15:20Z", Some(0.0), Some("approved")),
            row("verify:x", "2023-11-14T22:15:20Z", Some(10.0), Some("green")),
            row("approval", "2023-11-14T22:15:40Z", None, None),
        ];
        // now = 22:17:20 → the open approval ran 110 s since the checks ended at 22:15:30.
        let now = ms("2023-11-14T22:17:20Z").unwrap();
        let c = of(&t, &rows, now);
        assert_eq!(c.parts.waiting, Some(60.0 + 110.0), "60 s on the first approval, 110 s so far on the open one");
        // No step before the approval carries an elapsed: nothing to compute, no guess.
        let rows = vec![row("approval", "2023-11-14T22:15:20Z", Some(0.0), Some("approved")), row("land", "2023-11-14T22:15:20Z", Some(1.0), Some("green"))];
        assert_eq!(of(&t, &rows, now).parts.waiting, None);
    }

    #[test]
    fn an_open_task_counts_to_now() {
        let t = task("2023-11-14T22:13:20Z");
        let rows = vec![agent("2023-11-14T22:13:20Z", 700.0, serde_json::json!({"input": 10, "output": 1, "cached": 0}), 1)];
        let now = ms("2023-11-14T22:25:20Z").unwrap();
        let c = of(&t, &rows, now);
        assert_eq!(c.parts.total, Some(720.0));
        assert_eq!(total_words(c.parts.total, true), "open for 12 m 0 s");
        assert_eq!(total_words(None, true), "—");
        // A task whose timestamps cannot be read shows a dash.
        let t = task("not a date");
        assert_eq!(of(&t, &rows, now).parts.total, None);
    }

    #[test]
    fn the_model_is_the_one_of_the_session_that_opened_the_task() {
        let mut s = crate::model::Session { model: Some("deepseek-v4-flash".into()), tasks_created: Some(vec!["t".into()]), ..Default::default() };
        assert_eq!(model_name(&[s.clone()], "t"), Some("deepseek-v4-flash"));
        assert_eq!(model_name(&[s.clone()], "other"), None);
        s.model = None;
        assert_eq!(model_name(&[s], "t"), None);
    }

    #[test]
    fn the_task_model_is_the_views_then_the_agent_rows() {
        let rows = vec![
            Activity { kind: "agent".into(), result: Some(serde_json::json!({"model": "old-model"})), ..Default::default() },
            Activity { kind: "verify".into(), result: Some(serde_json::json!({"model": "not-this"})), ..Default::default() },
            Activity { kind: "agent".into(), result: Some(serde_json::json!({"model": "new-model"})), ..Default::default() },
        ];
        assert_eq!(task_model(Some("from-view"), &rows), Some("from-view"));
        assert_eq!(task_model(Some("  "), &rows), Some("new-model"), "the newest agent round's model");
        assert_eq!(task_model(None, &rows), Some("new-model"));
        assert_eq!(task_model(None, &[]), None);
        assert_eq!(task_model(None, &[Activity { kind: "agent".into(), result: Some(serde_json::json!({"model": ""})), ..Default::default() }]), None, "an empty model is no model");
    }

    #[test]
    fn a_running_round_joins_the_finished_ones_and_counts_as_a_round() {
        let t = task("2023-11-14T22:13:20Z");
        // One finished round, then a rework round still running.
        let rows = vec![agent("2023-11-14T22:13:20Z", 100.0, serde_json::json!({"input": 600_000, "output": 1_000, "cached": 300_000}), 4)];
        let live = crate::model::LiveRound {
            kind: "agent".into(),
            elapsed_s: 50.0,
            model_calls: 2,
            tokens: crate::model::LiveTokens { input: 400_000, output: 3_000, cached: 100_000 },
            ..Default::default()
        };
        let c = with_live(of(&t, &rows, NOW), Some(&live));
        assert_eq!(c.model.rounds, 2, "the running round counts");
        assert_eq!(c.model.input, Some(1_000_000));
        assert_eq!(c.model.output, Some(4_000));
        assert_eq!(c.model.cached_pct, Some(40), "the share of the summed input, as two finished rounds would read");
        assert_eq!(c.model.turns, Some(6));
        assert_eq!(c.parts.agent, Some(150.0), "the running developer round's time joins the agent's");
        assert_eq!(model_words(&c.model), "1.00M in · 4.0k out · 40% cached · 2 rounds · 6 turns");

        // A review round running: the strip is the agent's rounds and stays as it was. A
        // finished review row is not in it either, so nothing may fall back once the review
        // is done (the reviewer's calls are said on the line under the band, not here).
        let review = crate::model::LiveRound { kind: "review".into(), elapsed_s: 50.0, model_calls: 1, tokens: crate::model::LiveTokens { input: 100, output: 10, cached: 0 }, ..Default::default() };
        let c = with_live(of(&t, &rows, NOW), Some(&review));
        assert_eq!((c.model.rounds, c.model.input, c.model.output, c.parts.agent), (1, Some(600_000), Some(1_000), Some(100.0)));
        assert_eq!(c, of(&t, &rows, NOW), "a review round leaves every figure where the finished rows put it");

        // A round that just began: it counts, and says no tokens yet rather than a zero.
        let c = with_live(of(&t, &rows, NOW), Some(&crate::model::LiveRound::default()));
        assert_eq!((c.model.rounds, c.model.input, c.model.turns), (2, Some(600_000), Some(4)), "an empty live view adds no tokens and no turns");
        assert_eq!(with_live(of(&t, &rows, NOW), None).model.rounds, 1);
        assert_eq!(task_model_live(None, &[], Some("glm-5.4")), Some("glm-5.4"));
        let recorded = vec![Activity { kind: "agent".into(), result: Some(serde_json::json!({"model": "old-model"})), ..Default::default() }];
        assert_eq!(task_model_live(None, &recorded, Some("glm-5.4")), Some("old-model"), "a finished row's model is the task's");
    }

    #[test]
    fn the_parts_are_said_in_plain_words() {
        assert_eq!(plain_secs(0.4), "0 s");
        assert_eq!(plain_secs(220.0), "3 m 40 s");
        assert_eq!(plain_secs(3720.0), "62 m 0 s");
        assert_eq!(total_words(Some(220.0), false), "3 m 40 s");
    }
}
