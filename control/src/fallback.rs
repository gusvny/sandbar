#![allow(unreachable_pub)]
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gateway::ModelInfo;
use crate::store::ActivityRow;

pub const MAX_FALLBACK: usize = 3;

pub fn now_epoch() -> i64 {
    chrono::Utc::now().timestamp()
}

pub const PROVIDER_QUOTA: &str = "provider_quota";

pub const INFRASTRUCTURE: &str = "infrastructure";

pub const NOT_SERVED: &str = "not_served";

pub fn chain(declared: &str, fallback: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in std::iter::once(declared).chain(fallback.iter().map(String::as_str)) {
        let entry = entry.trim();
        if entry.is_empty() || out.iter().any(|seen| seen == entry) {
            continue;
        }
        out.push(entry.to_owned());
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub route: String,
    pub cause: String,
    #[serde(default)]
    pub reset_at: Option<String>,
    #[serde(default)]
    pub until: Option<i64>,
}

impl Mark {
    pub fn active(&self, now: i64) -> bool {
        self.until.is_none_or(|until| until > now)
    }

    fn tells_at_least_as_much_as(&self, old: &Self, now: i64) -> bool {
        if !old.active(now) {
            return true;
        }
        (self.cause == PROVIDER_QUOTA || old.cause != PROVIDER_QUOTA) && (self.reset_at.is_some() || old.reset_at.is_none())
    }
}

#[derive(Default)]
struct Registry(Mutex<Vec<Mark>>);

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(Registry::default)
}

pub fn mark(route: &str, cause: &str, reset_at: Option<&str>) {
    let route = route.trim();
    if route.is_empty() {
        return;
    }
    let reset_at = reset_at.map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned);
    let until = reset_at.as_deref().and_then(epoch_of);
    let mark = Mark { route: route.to_owned(), cause: cause.to_owned(), reset_at, until };
    let mut marks = registry().0.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_epoch();
    match marks.iter().position(|m| m.route == mark.route) {
        Some(at) if !mark.tells_at_least_as_much_as(&marks[at], now) => {}
        Some(at) => marks[at] = mark,
        None => marks.push(mark),
    }
}

pub fn marks() -> Vec<Mark> {
    registry().0.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn clear_marks() {
    registry().0.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passed {
    pub route: String,
    pub why: String,
    #[serde(default)]
    pub cause: Option<String>,
    #[serde(default)]
    pub reset_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub model: String,
    pub declared: String,
    pub moved: bool,
    #[serde(default)]
    pub passed: Vec<Passed>,
}

pub fn mark_of(route: &str, catalog: Option<&[ModelInfo]>, marks: &[Mark], now: i64) -> Option<Mark> {
    if let Some(entry) = catalog.and_then(|c| c.iter().find(|m| m.id == route)) {
        if let Some(until) = entry.exhausted_until.filter(|until| *until > now) {
            return Some(Mark { route: route.to_owned(), cause: PROVIDER_QUOTA.to_owned(), reset_at: entry.exhausted_reset_at.clone(), until: Some(until) });
        }
    }
    marks.iter().rev().find(|m| m.route == route && m.active(now)).cloned()
}

pub fn choose(declared: &str, fallback: &[String], catalog: Option<&[ModelInfo]>, marks: &[Mark], now: i64) -> Choice {
    let declared = declared.trim().to_owned();
    let Some(catalog) = catalog else {
        return Choice { model: declared.clone(), declared, moved: false, passed: Vec::new() };
    };
    let entries = chain(declared.as_str(), fallback);
    let mut passed = Vec::new();
    for entry in &entries {
        if !catalog.iter().any(|m| m.id == *entry) {
            passed.push(Passed { route: entry.clone(), why: "the gateway does not serve it".to_owned(), cause: Some(NOT_SERVED.to_owned()), reset_at: None });
            continue;
        }
        if let Some(mark) = mark_of(entry, Some(catalog), marks, now) {
            passed.push(Passed {
                route: entry.clone(),
                why: "it is marked exhausted".to_owned(),
                cause: Some(mark.cause),
                reset_at: mark.reset_at,
            });
            continue;
        }
        return Choice { model: entry.clone(), declared: declared.clone(), moved: *entry != declared, passed };
    }
    Choice { model: declared.clone(), declared, moved: false, passed }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    pub role: String,
    pub round: i64,
    #[serde(default)]
    pub after: Option<i64>,
    pub from: String,
    pub to: String,
    pub cause: String,
    #[serde(default)]
    pub reset_at: Option<String>,
}

impl Switch {
    pub fn line(&self) -> String {
        let turn = if self.role == "reviewer" { "review turn" } else { "turn" };
        let what = self.what();
        match self.after {
            Some(prev) => format!("{turn} {prev}: {what}; the next round ran on {}", self.to),
            None => format!("{turn} {}: ran on {} because {what}", self.round, self.to),
        }
    }

    fn what(&self) -> String {
        if self.cause == PROVIDER_QUOTA {
            match &self.reset_at {
                Some(at) => format!("{} reported its provider's usage limit (resets at {at})", self.from),
                None => format!("{} reported its provider's usage limit", self.from),
            }
        } else if self.cause == NOT_SERVED {
            format!("{} is not a route the gateway serves", self.from)
        } else {
            format!("{} kept breaking the connection past its retries", self.from)
        }
    }
}

pub fn switches_of(acts: &[ActivityRow]) -> Vec<Switch> {
    let mut out = Vec::new();
    for row in acts {
        if row.kind != "agent" && row.kind != "review" {
            continue;
        }
        let Some(switch) = row.result.as_ref().and_then(|r| r.get("switch")) else { continue };
        let Ok(switch) = serde_json::from_value::<Switch>(switch.clone()) else { continue };
        out.push(switch);
    }
    out
}

pub fn model_used(acts: &[ActivityRow]) -> String {
    acts.iter()
        .rev()
        .find(|a| a.kind == "agent")
        .and_then(|a| a.result.as_ref())
        .and_then(|r| r.get("model"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedFrom {
    pub from: String,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundSource {
    pub round: i64,
    pub role: String,
    pub model: String,
    pub sources: Vec<String>,
    pub moved_from: Vec<MovedFrom>,
}

fn named(value: Option<&Value>, key: &str) -> Option<String> {
    value.and_then(|v| v.get(key)).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

pub fn recorded_declared_model(acts: &[ActivityRow]) -> Option<String> {
    acts.iter().rev().find(|a| a.kind == "agent").and_then(|a| named(a.result.as_ref(), "declared_model"))
}

pub fn declared_model(recorded: Option<String>, overrides: &Value, role_model: Option<&str>) -> String {
    recorded.or_else(|| crate::roles::model_override(overrides, crate::roles::TASK_ROLE)).or_else(|| role_model.map(str::trim).filter(|m| !m.is_empty()).map(str::to_owned)).unwrap_or_default()
}

pub fn round_sources(acts: &[ActivityRow], declared: &str) -> Vec<RoundSource> {
    let mut rounds: Vec<RoundSource> = Vec::new();
    for row in acts.iter().filter(|row| row.kind == "agent") {
        let round = row.round.unwrap_or(1).max(1);
        let tokens = row.tokens.as_ref();
        let source = RoundSource {
            round,
            role: crate::roles::TASK_ROLE.to_owned(),
            model: named(row.result.as_ref(), "model").or_else(|| named(row.result.as_ref(), "declared_model")).unwrap_or_else(|| declared.to_owned()),
            sources: tokens.and_then(|t| t.get("sources")).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
            moved_from: tokens
                .and_then(|t| t.get("moved_from"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|moved| serde_json::from_value::<MovedFrom>(moved.clone()).ok()).collect())
                .unwrap_or_default(),
        };
        match rounds.iter_mut().find(|seen| seen.round == round) {
            Some(seen) => *seen = source,
            None => rounds.push(source),
        }
    }
    rounds.sort_by_key(|round| round.round);
    rounds
}

pub fn route_of(row: &ActivityRow) -> Option<&str> {
    let result = row.result.as_ref()?;
    result.get("model_route").and_then(Value::as_str).or_else(|| result.get("model").and_then(Value::as_str))
}

pub fn switch_of(role: &str, round: i64, choice: &Choice, previous: Option<&ActivityRow>) -> Option<Switch> {
    if !choice.moved {
        return None;
    }
    let previous_route = previous.and_then(route_of);
    let failed = match previous_route {
        Some(route) => choice.passed.iter().find(|p| p.route == route).or_else(|| choice.passed.first())?,
        None => choice.passed.first()?,
    };
    let mut cause = failed.cause.clone().unwrap_or_else(|| INFRASTRUCTURE.to_owned());
    let mut reset_at = failed.reset_at.clone();
    let mut after = None;
    if let Some(prev) = previous.filter(|p| route_of(p) == Some(failed.route.as_str())) {
        let result = prev.result.as_ref();
        let quota = result.and_then(|r| r.get("quota")).and_then(Value::as_bool).unwrap_or(false);
        let stated = result.and_then(|r| r.get("cause")).and_then(Value::as_str);
        if quota || stated == Some(INFRASTRUCTURE) {
            cause = if quota { PROVIDER_QUOTA.to_owned() } else { INFRASTRUCTURE.to_owned() };
            if let Some(stated) = result.and_then(|r| r.get("reset_at")).and_then(Value::as_str) {
                reset_at = Some(stated.to_owned());
            }
            after = prev.round;
        }
    }
    Some(Switch { role: role.to_owned(), round, after, from: failed.route.clone(), to: choice.model.clone(), cause, reset_at })
}

pub fn epoch_of(text: &str) -> Option<i64> {
    let text = text.trim();
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) {
        return Some(at.timestamp());
    }
    let stripped = text.trim_end_matches(['Z', 'z']);
    for shape in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"] {
        if let Ok(at) = chrono::NaiveDateTime::parse_from_str(stripped, shape) {
            return Some(at.and_utc().timestamp());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, exhausted_until: Option<i64>) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            vision: false,
            context_window: None,
            max_output_tokens: None,
            thinking_format: None,
            reasoning_efforts: None,
            exhausted_until,
            exhausted_reset_at: exhausted_until.map(|_| "2026-12-07 06:26:18".to_owned()),
        }
    }

    fn fallback(routes: &[&str]) -> Vec<String> {
        routes.iter().map(|r| (*r).to_string()).collect()
    }

    fn lock_marks() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn a_chain_is_the_declared_model_then_the_fallback_routes() {
        assert_eq!(chain("glm-5.4", &fallback(&["deepseek-v4-flash"])), vec!["glm-5.4", "deepseek-v4-flash"]);
        assert_eq!(chain("glm-5.4", &[]), vec!["glm-5.4"], "a role without fallback is one entry, as today");
        assert_eq!(chain("glm-5.4", &fallback(&[" glm-5.4 ", "", "deepseek-v4-flash"])), vec!["glm-5.4", "deepseek-v4-flash"], "a repeat and an empty entry are left out");
    }

    #[test]
    fn a_chain_whose_first_entry_is_marked_exhausted_picks_the_second() {
        let catalog = vec![model("glm-5.4", None), model("deepseek-v4-flash", None)];
        let marks = vec![Mark { route: "glm-5.4".into(), cause: PROVIDER_QUOTA.into(), reset_at: Some("2026-12-07 06:26:18".into()), until: None }];
        let choice = choose("glm-5.4", &fallback(&["deepseek-v4-flash"]), Some(&catalog), &marks, 1_800_000_000);
        assert_eq!(choice.model, "deepseek-v4-flash");
        assert_eq!(choice.declared, "glm-5.4");
        assert!(choice.moved);
        assert_eq!(choice.passed.len(), 1);
        assert_eq!(choice.passed[0].route, "glm-5.4");
        assert_eq!(choice.passed[0].cause.as_deref(), Some(PROVIDER_QUOTA));
        assert_eq!(choice.passed[0].reset_at.as_deref(), Some("2026-12-07 06:26:18"));
    }

    #[test]
    fn a_role_without_fallback_runs_the_declared_model_as_today_even_when_it_is_marked() {
        let catalog = vec![model("glm-5.4", None)];
        let marks = vec![Mark { route: "glm-5.4".into(), cause: PROVIDER_QUOTA.into(), reset_at: None, until: None }];
        let choice = choose("glm-5.4", &[], Some(&catalog), &marks, 1_800_000_000);
        assert_eq!(choice.model, "glm-5.4");
        assert!(!choice.moved);
        assert_eq!(choice.passed.len(), 1);
    }

    #[test]
    fn a_chain_whose_first_entry_answers_picks_the_first() {
        let catalog = vec![model("glm-5.4", None), model("deepseek-v4-flash", None)];
        let choice = choose("glm-5.4", &fallback(&["deepseek-v4-flash"]), Some(&catalog), &[], 1_800_000_000);
        assert_eq!(choice.model, "glm-5.4");
        assert!(!choice.moved);
        assert!(choice.passed.is_empty());
    }

    #[test]
    fn the_gateways_own_mark_is_read_from_the_catalogue_and_lapses_at_its_reset() {
        let catalog = vec![model("glm-5.4", Some(1_800_000_600)), model("deepseek-v4-flash", None)];
        let choice = choose("glm-5.4", &fallback(&["deepseek-v4-flash"]), Some(&catalog), &[], 1_800_000_000);
        assert_eq!(choice.model, "deepseek-v4-flash", "the gateway's 429 mark moves the chain");
        assert_eq!(choice.passed[0].cause.as_deref(), Some(PROVIDER_QUOTA));
        let later = choose("glm-5.4", &fallback(&["deepseek-v4-flash"]), Some(&catalog), &[], 1_800_000_700);
        assert_eq!(later.model, "glm-5.4", "past the reset time the first entry is preferred again");
    }

    #[test]
    fn an_entry_the_gateway_does_not_serve_is_passed_over_and_the_declared_model_runs_when_none_is_left() {
        let catalog = vec![model("deepseek-v4-flash", None)];
        let choice = choose("glm-5.4", &fallback(&["typo-model", "deepseek-v4-flash"]), Some(&catalog), &[], 1_800_000_000);
        assert_eq!(choice.model, "deepseek-v4-flash");
        assert_eq!(choice.passed.iter().map(|p| p.route.as_str()).collect::<Vec<_>>(), vec!["glm-5.4", "typo-model"]);

        let none = vec![model("another", None)];
        let choice = choose("glm-5.4", &fallback(&["deepseek-v4-flash"]), Some(&none), &[], 1_800_000_000);
        assert_eq!(choice.model, "glm-5.4", "nothing qualifies: the declared model runs, as today");
        assert!(!choice.moved);
        assert_eq!(choice.passed.len(), 2);
    }

    #[test]
    fn a_passed_over_entry_the_gateway_does_not_serve_is_not_reported_as_a_broken_connection() {
        let catalog = vec![model("deepseek-v4-flash", None)];
        let choice = choose("typo-model", &fallback(&["deepseek-v4-flash"]), Some(&catalog), &[], 1_800_000_000);
        assert_eq!(choice.model, "deepseek-v4-flash");
        assert_eq!(choice.passed[0].cause.as_deref(), Some(NOT_SERVED));
        let failed = row(1, "agent", 1, serde_json::json!({"model": "typo-model", "model_route": "typo-model", "status": "failed", "cause": "agent"}));
        let switch = switch_of("developer", 2, &choice, Some(&failed)).unwrap();
        assert_eq!(switch.cause, NOT_SERVED);
        assert_eq!(switch.line(), "turn 2: ran on deepseek-v4-flash because typo-model is not a route the gateway serves");
    }

    #[test]
    fn a_mark_that_knows_less_does_not_replace_one_that_knows_more() {
        let reset = "2030-01-02 03:04:05";
        let old = Mark { route: "glm-5.4".into(), cause: PROVIDER_QUOTA.into(), reset_at: Some(reset.into()), until: epoch_of(reset) };
        let transport = Mark { route: "glm-5.4".into(), cause: INFRASTRUCTURE.into(), reset_at: None, until: None };
        assert!(!transport.tells_at_least_as_much_as(&old, 1_800_000_000), "the transport mark would drop the reset time the 429 named");
        assert!(old.tells_at_least_as_much_as(&transport, 1_800_000_000));
        assert!(transport.tells_at_least_as_much_as(&old, epoch_of(reset).unwrap() + 1), "a mark that has lapsed is replaced by anything");
    }

    #[test]
    fn an_interrupt_mark_does_not_erase_the_quota_mark_and_its_reset_time() {
        let _guard = lock_marks();
        clear_marks();
        let reset = "2030-01-02 03:04:05";
        mark("glm-5.4", PROVIDER_QUOTA, Some(reset));
        mark("glm-5.4", INFRASTRUCTURE, None);
        assert_eq!(marks().len(), 1);
        assert_eq!(marks()[0].cause, PROVIDER_QUOTA);
        assert_eq!(marks()[0].reset_at.as_deref(), Some(reset), "the reset time the round recorded stays on the mark");
        mark("glm-5.4", PROVIDER_QUOTA, Some("2030-02-03 04:05:06"));
        assert_eq!(marks()[0].reset_at.as_deref(), Some("2030-02-03 04:05:06"), "a fresher quota mark replaces it");
        mark("deepseek-v4-flash", INFRASTRUCTURE, None);
        assert_eq!(marks().len(), 2, "another route gets its own mark");
        clear_marks();
    }

    #[test]
    fn a_catalogue_that_could_not_be_read_leaves_the_declared_model_alone() {
        let marks = vec![Mark { route: "glm-5.4".into(), cause: PROVIDER_QUOTA.into(), reset_at: None, until: None }];
        let choice = choose("glm-5.4", &fallback(&["deepseek-v4-flash"]), None, &marks, 1_800_000_000);
        assert_eq!(choice.model, "glm-5.4", "the gateway did not answer; nothing about availability can be checked");
    }

    fn row(id: i64, kind: &str, round: i64, result: Value) -> ActivityRow {
        ActivityRow {
            id,
            task_id: "261207-fa11".into(),
            kind: kind.into(),
            round: Some(round),
            started_at: "2026-12-07T00:00:00Z".into(),
            elapsed_s: Some(1.0),
            tokens: None,
            turns: Some(1),
            status: Some("failed".into()),
            result: Some(result),
            attempts: None,
            reason: None,
            attempt: Some(1),
        }
    }

    #[test]
    fn a_round_that_ended_on_the_provider_quota_records_the_switch_and_the_next_round_runs_on_the_second_entry() {
        let _guard = lock_marks();
        clear_marks();
        let catalog = vec![model("glm-5.4", None), model("deepseek-v4-flash", None)];
        let reset = "2030-01-02 03:04:05";
        let first = row(1, "agent", 1, serde_json::json!({
            "model": "glm-5.4", "model_route": "glm-5.4", "status": "failed",
            "cause": "infrastructure", "quota": true, "reset_at": reset,
        }));
        mark("glm-5.4", PROVIDER_QUOTA, Some(reset));
        let acts = vec![first];
        let next = choose("glm-5.4", &fallback(&["deepseek-v4-flash"]), Some(&catalog), &marks(), 1_800_000_000);
        assert_eq!(next.model, "deepseek-v4-flash", "the round after the quota runs on the next entry");
        let switch = switch_of("developer", 2, &next, acts.last()).unwrap();
        assert_eq!((switch.from.as_str(), switch.to.as_str(), switch.after), ("glm-5.4", "deepseek-v4-flash", Some(1)));
        assert_eq!(switch.cause, PROVIDER_QUOTA);
        assert_eq!(switch.reset_at.as_deref(), Some(reset), "the reset time the 429 named travels with the switch");
        let second = row(2, "agent", 2, serde_json::json!({"model": "deepseek-v4-flash", "switch": switch}));
        assert_eq!(
            switches_of(&acts[..1].iter().cloned().chain(std::iter::once(second)).collect::<Vec<_>>())[0].line(),
            "turn 1: glm-5.4 reported its provider's usage limit (resets at 2030-01-02 03:04:05); the next round ran on deepseek-v4-flash"
        );
        clear_marks();
    }

    #[test]
    fn a_third_entry_after_a_second_429_names_the_entry_that_actually_failed() {
        let catalog = vec![model("glm-5.4", None), model("deepseek-v4-flash", None), model("deepseek-v4-pro", None)];
        let marks = vec![
            Mark { route: "glm-5.4".into(), cause: PROVIDER_QUOTA.into(), reset_at: None, until: None },
            Mark { route: "deepseek-v4-flash".into(), cause: PROVIDER_QUOTA.into(), reset_at: None, until: None },
        ];
        let second = row(2, "agent", 2, serde_json::json!({
            "model": "deepseek-v4-flash", "model_route": "deepseek-v4-flash", "status": "failed",
            "cause": "infrastructure", "quota": true, "reset_at": "2030-01-02 03:04:05",
        }));
        let choice = choose("glm-5.4", &fallback(&["deepseek-v4-flash", "deepseek-v4-pro"]), Some(&catalog), &marks, 1_800_000_000);
        assert_eq!(choice.model, "deepseek-v4-pro");
        let switch = switch_of("developer", 3, &choice, Some(&second)).unwrap();
        assert_eq!((switch.from.as_str(), switch.after), ("deepseek-v4-flash", Some(2)), "the entry that failed is the one the last round ran on");
        assert_eq!(switch.reset_at.as_deref(), Some("2030-01-02 03:04:05"));
    }

    #[test]
    fn a_mark_that_predates_the_task_is_not_blamed_on_a_round_that_ended_well() {
        let catalog = vec![model("glm-5.4", None), model("deepseek-v4-flash", None)];
        let marks = vec![Mark { route: "glm-5.4".into(), cause: PROVIDER_QUOTA.into(), reset_at: None, until: None }];
        let done = row(1, "agent", 1, serde_json::json!({"model": "glm-5.4", "model_route": "glm-5.4", "status": "done"}));
        let choice = choose("glm-5.4", &fallback(&["deepseek-v4-flash"]), Some(&catalog), &marks, 1_800_000_000);
        let switch = switch_of("developer", 2, &choice, Some(&done)).unwrap();
        assert_eq!(switch.after, None, "the earlier round did not report a limit, so it is not the round that failed");
        assert_eq!(switch.cause, PROVIDER_QUOTA, "the mark is the provider's, wherever it was made");
        assert_eq!(switch.line(), "turn 2: ran on deepseek-v4-flash because glm-5.4 reported its provider's usage limit");
    }

    fn agent_row(id: i64, round: i64, result: Value, tokens: Option<Value>) -> ActivityRow {
        ActivityRow { id, kind: "agent".into(), round: Some(round), status: Some("done".into()), result: Some(result.clone()), tokens, ..row(id, "agent", round, result) }
    }

    #[test]
    fn every_agent_round_is_listed_with_the_sources_that_ran_it_and_each_move() {
        let moves = serde_json::json!([{"from": "zai-a/glm-5.4", "why": "quota"}, {"from": "zai-c/glm-5.4", "why": "timed out"}]);
        let acts = vec![
            agent_row(1, 1, serde_json::json!({"model": "glm-5.4", "declared_model": "glm-5.4"}), Some(serde_json::json!({"input": 1, "sources": ["zai-a/glm-5.4"], "moved_from": []}))),
            row(2, "verify:tests", 1, serde_json::json!({"verdict": "green"})),
            agent_row(3, 2, serde_json::json!({"model": "glm-5.4", "declared_model": "glm-5.4"}), Some(serde_json::json!({"input": null, "sources": [], "moved_from": [], "usage_source": "none"}))),
            agent_row(4, 2, serde_json::json!({"model": "glm-5.4", "declared_model": "glm-5.4"}), Some(serde_json::json!({"sources": ["zai-b/glm-5.4"], "moved_from": moves}))),
            agent_row(5, 3, serde_json::json!({"model": "deepseek-v4-flash"}), Some(serde_json::json!({"sources": ["opendesign/deepseek-v4-flash"], "moved_from": [{"from": "glm-5.4", "why": "not served"}]}))),
            row(6, "review", 1, serde_json::json!({"kind": "review", "tokens": {"sources": ["never-listed"]}})),
        ];
        let rounds = round_sources(&acts, "glm-5.4");
        assert_eq!(
            rounds,
            vec![
                RoundSource { round: 1, role: "developer".into(), model: "glm-5.4".into(), sources: vec!["zai-a/glm-5.4".into()], moved_from: Vec::new() },
                RoundSource { round: 2, role: "developer".into(), model: "glm-5.4".into(), sources: vec!["zai-b/glm-5.4".into()], moved_from: vec![MovedFrom { from: "zai-a/glm-5.4".into(), why: "quota".into() }, MovedFrom { from: "zai-c/glm-5.4".into(), why: "timed out".into() }] },
                RoundSource { round: 3, role: "developer".into(), model: "deepseek-v4-flash".into(), sources: vec!["opendesign/deepseek-v4-flash".into()], moved_from: vec![MovedFrom { from: "glm-5.4".into(), why: "not served".into() }] },
            ],
            "one entry per agent round, in round order: the latest attempt of a round is the round's, a review round's sources stay on its own record, and the model is the one the round ran on"
        );
        let moved_as = serde_json::to_value(&rounds[1]).unwrap();
        assert_eq!(moved_as["round"], 2);
        assert_eq!(moved_as["moved_from"], serde_json::json!([{"from": "zai-a/glm-5.4", "why": "quota"}, {"from": "zai-c/glm-5.4", "why": "timed out"}]), "a move is its source and its why, nothing more: {moved_as}");
        assert_eq!(round_sources(&acts[..1], ""), vec![RoundSource { round: 1, role: "developer".into(), model: "glm-5.4".into(), sources: vec!["zai-a/glm-5.4".into()], moved_from: Vec::new() }], "a round that recorded its model needs no declared one");
        let silent = agent_row(9, 1, Value::Null, Some(serde_json::json!({"sources": ["zai-a/glm-5.4"]})));
        assert_eq!(round_sources(&[silent.clone()], "glm-5.4")[0].model, "glm-5.4", "a round that recorded no model of its own ran on the declared one");
        assert_eq!(round_sources(&[silent], "").len(), 1, "a round with no model anywhere is still listed, with an empty name");
    }

    #[test]
    fn the_declared_model_is_what_a_round_recorded_then_the_override_then_the_roles() {
        assert_eq!(declared_model(Some("glm-5.3-flash".into()), &serde_json::json!({"developer": "override"}), Some("role-model")), "glm-5.3-flash".to_owned(), "what the rounds recorded wins");
        assert_eq!(declared_model(None, &serde_json::json!({"developer": "override"}), Some("role-model")), "override".to_owned(), "then the task's override");
        assert_eq!(declared_model(None, &serde_json::json!({}), Some(" role-model ")), "role-model".to_owned(), "then the role's own, trimmed");
        assert_eq!(declared_model(None, &serde_json::json!({}), Some(" ")), "", "a blank role model is none");
        let acts = vec![agent_row(1, 1, serde_json::json!({"model": "m", "declared_model": "glm-5.4"}), None)];
        assert_eq!(recorded_declared_model(&acts).as_deref(), Some("glm-5.4"));
        assert_eq!(recorded_declared_model(&acts[..0]), None);
    }

    #[test]
    fn a_round_that_did_not_move_records_no_switch() {
        let catalog = vec![model("glm-5.4", None), model("deepseek-v4-flash", None)];
        let first = row(1, "agent", 1, serde_json::json!({"model": "glm-5.4", "model_route": "glm-5.4", "status": "done"}));
        let choice = choose("glm-5.4", &fallback(&["deepseek-v4-flash"]), Some(&catalog), &[], 1_800_000_000);
        assert_eq!(choice.model, "glm-5.4");
        assert_eq!(switch_of("developer", 2, &choice, Some(&first)), None, "a round on the first entry is no move");
    }

    #[test]
    fn a_switch_line_says_the_cause_the_entry_and_the_reset_time() {
        let line = Switch {
            role: "developer".into(),
            round: 4,
            after: Some(3),
            from: "glm-5.4".into(),
            to: "deepseek-v4-flash".into(),
            cause: PROVIDER_QUOTA.into(),
            reset_at: Some("2026-12-07 06:26:18".into()),
        };
        assert_eq!(line.line(), "turn 3: glm-5.4 reported its provider's usage limit (resets at 2026-12-07 06:26:18); the next round ran on deepseek-v4-flash");
        let review = Switch { role: "reviewer".into(), round: 2, after: Some(1), reset_at: None, ..line.clone() };
        assert_eq!(review.line(), "review turn 1: glm-5.4 reported its provider's usage limit; the next round ran on deepseek-v4-flash");
        let transport = Switch { role: "developer".into(), round: 2, after: None, from: "glm-5.4".into(), to: "deepseek-v4-flash".into(), cause: INFRASTRUCTURE.into(), reset_at: None };
        assert!(transport.line().contains("ran on deepseek-v4-flash") && transport.line().contains("kept breaking the connection"), "{}", transport.line());
    }

    #[test]
    fn a_reset_time_the_provider_states_is_read_as_the_marks_end() {
        let stated = chrono::NaiveDate::from_ymd_opt(2026, 12, 4).unwrap().and_hms_opt(6, 26, 18).unwrap().and_utc().timestamp();
        assert_eq!(epoch_of("2026-12-04 06:26:18"), Some(stated));
        assert_eq!(epoch_of("2026-12-04T06:26:18Z"), Some(stated));
        assert_eq!(epoch_of("2026-12-04T06:26:18+00:00"), Some(stated));
        assert_eq!(epoch_of("2026-12-04 06:26"), Some(stated - 18));
        assert_eq!(epoch_of("soon"), None, "a time this process cannot read keeps the mark for its life");
        let mark = Mark { route: "glm-5.4".into(), cause: PROVIDER_QUOTA.into(), reset_at: Some("2026-12-04 06:26:18".into()), until: Some(stated) };
        assert!(mark.active(stated - 1));
        assert!(!mark.active(stated), "at the stated time the mark is over");
    }
}
