#![allow(unreachable_pub)]
use serde_json::{Value, json};
use std::path::Path;

use rpi_agent::AgentMessage;
use rpi_harness::session::types::Entry;

pub const GATEWAY_USAGE_MISSING: &str = "gateway usage missing";

pub const USAGE_SOURCE_NONE: &str = "none";

pub const USAGE_SOURCE_GATEWAY: &str = "gateway";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Figures {
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub cached: Option<i64>,
}

impl Figures {
    pub fn known(&self) -> bool {
        self.input.is_some() || self.output.is_some() || self.cached.is_some()
    }

    pub fn of_gateway(usage: &Value) -> Figures {
        let figure = |key: &str| usage.get(key).and_then(Value::as_i64);
        Figures { input: figure("prompt_tokens"), output: figure("completion_tokens"), cached: figure("cache_read_tokens") }
    }

    pub fn of_agent(usage: &rpi_ai::types::Usage) -> Figures {
        Figures { input: Some(usage.input + usage.cache_read + usage.cache_write), output: Some(usage.output), cached: Some(usage.cache_read) }
    }

    pub fn reported(usage: &rpi_ai::types::Usage) -> bool {
        usage.input != 0 || usage.output != 0 || usage.cache_read != 0 || usage.cache_write != 0
    }

    pub fn add(&mut self, other: Figures) {
        self.input = sum(self.input, other.input);
        self.output = sum(self.output, other.output);
        self.cached = sum(self.cached, other.cached);
    }

    pub fn disagrees_with(&self, gateway: &Figures) -> bool {
        let pair = |mine: Option<i64>, theirs: Option<i64>| match (mine, theirs) {
            (Some(mine), Some(theirs)) => Some(mine != theirs),
            _ => None,
        };
        [pair(self.input, gateway.input), pair(self.output, gateway.output), pair(self.cached, gateway.cached)].into_iter().flatten().any(|differs| differs)
    }

    pub fn said(&self) -> String {
        let word = |figure: Option<i64>| figure.map(|n| n.to_string()).unwrap_or_else(|| "unknown".to_owned());
        format!("{} in, {} out, {} cached", word(self.input), word(self.output), word(self.cached))
    }

    pub fn to_value(&self) -> Value {
        json!({"input": self.input, "output": self.output, "cached": self.cached})
    }
}

fn sum(mine: Option<i64>, theirs: Option<i64>) -> Option<i64> {
    match (mine, theirs) {
        (Some(mine), Some(theirs)) => Some(mine + theirs),
        (Some(only), None) | (None, Some(only)) => Some(only),
        (None, None) => None,
    }
}

pub fn sources_of(usage: &Value) -> Vec<String> {
    let mut routes: Vec<String> = Vec::new();
    for source in usage.get("sources").and_then(Value::as_array).into_iter().flatten() {
        match source.get("route").and_then(Value::as_str).map(str::to_owned) {
            Some(route) if !route.is_empty() && !routes.contains(&route) => routes.push(route),
            _ => {}
        }
    }
    routes
}

pub fn prompt_counted(usage: Option<&Value>) -> Option<usize> {
    let count = |key: &str| usage.and_then(|usage| usage.get(key)).and_then(Value::as_i64).unwrap_or(0);
    let prompt = count("input") + count("cacheRead") + count("cacheWrite");
    (prompt > 0).then_some(prompt as usize)
}

pub fn moved_from_of(usage: &Value) -> Vec<Value> {
    let mut moves: Vec<Value> = Vec::new();
    for moved in usage.get("moved_from").and_then(Value::as_array).into_iter().flatten() {
        let (Some(from), Some(why)) = (moved.get("from").and_then(Value::as_str), moved.get("why").and_then(Value::as_str)) else { continue };
        let already = moves.iter().any(|seen| seen["from"] == from && seen["why"] == why);
        if !from.is_empty() && !already {
            moves.push(json!({"from": from, "why": why}));
        }
    }
    moves
}

pub fn classes_of(usage: &Value) -> Option<Value> {
    usage.get("classes").filter(|classes| classes.is_object()).cloned()
}

pub fn turn_record(token_id: &str, usage: Option<Value>, answered: Option<&Value>) -> Value {
    let mut record = json!({"token_id": token_id, "usage": usage});
    record["sources"] = json!(answered.map(sources_of).unwrap_or_default());
    record["moved_from"] = json!(answered.map(moved_from_of).unwrap_or_default());
    if let Some(classes) = answered.and_then(classes_of) {
        record["classes"] = classes;
    }
    if record["usage"].is_null() {
        record["usage_missing"] = json!(GATEWAY_USAGE_MISSING);
    }
    record
}

pub fn disagreement_line(agent: &Figures, gateway: &Figures) -> String {
    format!("usage disagreement: the agent reported {}; the gateway's rows hold {}", agent.said(), gateway.said())
}

pub fn disagreement_event(role: &str, round: i64, agent: &Figures, gateway: &Figures) -> Value {
    json!({
        "round": round,
        "role": role,
        "agent": agent.to_value(),
        "gateway": {"prompt": gateway.input, "completion": gateway.output, "cache_read": gateway.cached},
    })
}

pub async fn turn_records(path: &Path) -> Vec<Value> {
    let Ok((entries, _)) = crate::transcript::transcript_entries(path).await else { return Vec::new() };
    entries
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Custom(custom) if custom.custom_type == crate::transcript::USAGE_ENTRY_TYPE => custom.data,
            _ => None,
        })
        .collect()
}

pub async fn agent_usage_since(path: &Path, since_ms: i64) -> Option<Figures> {
    let (entries, _) = crate::transcript::transcript_entries(path).await.ok()?;
    let mut total = Figures::default();
    let mut reported = false;
    for entry in &entries {
        let Entry::Message(message) = entry else { continue };
        if message.base.timestamp < since_ms {
            continue;
        }
        let AgentMessage::Assistant(assistant) = &message.message else { continue };
        reported |= Figures::reported(&assistant.usage);
        total.add(Figures::of_agent(&assistant.usage));
    }
    reported.then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gateway(prompt: Option<i64>, completion: Option<i64>, cache_read: Option<i64>) -> Figures {
        Figures { input: prompt, output: completion, cached: cache_read }
    }

    #[test]
    fn the_gateways_figures_are_its_rows_sums_and_absent_ones_stay_unknown() {
        let usage = json!({"prompt_tokens": 12000, "completion_tokens": null, "cache_read_tokens": 8000, "requests": 10});
        assert_eq!(Figures::of_gateway(&usage), gateway(Some(12000), None, Some(8000)));
        assert!(!Figures::of_gateway(&Value::Null).known(), "no answer: nothing is known, and no zero is invented");
        assert!(Figures::of_gateway(&usage).known());
        assert_eq!(gateway(Some(12000), None, Some(8000)).said(), "12000 in, unknown out, 8000 cached");
    }

    #[test]
    fn the_agents_figures_count_the_whole_prompt_the_model_read() {
        let usage = rpi_ai::types::Usage { input: 4000, output: 3000, cache_read: 7000, cache_write: 1000, ..rpi_ai::types::Usage::zero() };
        assert_eq!(Figures::of_agent(&usage), gateway(Some(12000), Some(3000), Some(7000)), "input is the fresh input plus what was read from and written to the cache, the same whole prompt the gateway's rows hold");
        assert!(!Figures::reported(&rpi_ai::types::Usage::zero()), "a call that reported no usage makes nothing known");
        let mut total = Figures::default();
        total.add(Figures::of_agent(&usage));
        total.add(gateway(None, Some(2), None));
        assert_eq!(total, gateway(Some(12000), Some(3002), Some(7000)), "a side that is unknown on one message is summed from the others");
    }

    #[test]
    fn the_prompt_a_request_record_says_the_provider_counted_is_its_whole_input() {
        assert_eq!(prompt_counted(Some(&json!({ "input": 204_643, "cacheRead": 128, "cacheWrite": 0, "output": 131 }))), Some(204_771), "the fresh input and the cached parts, as the gateway's row counts them");
        assert_eq!(prompt_counted(Some(&json!({ "input": 3_476, "cacheRead": 204_736 }))), Some(208_212));
        assert_eq!(prompt_counted(Some(&json!({ "input": 0, "cacheRead": 0, "cacheWrite": 0 }))), None, "a call that came back without a count counted nothing");
        assert_eq!(prompt_counted(None), None, "nor did one that came back with no answer");
        assert_eq!(prompt_counted(Some(&json!({ "output": 5 }))), None, "an output alone is no prompt");
    }

    #[test]
    fn a_disagreement_is_one_token_apart_on_any_figure_both_sides_know() {
        let agent = gateway(Some(12000), Some(3000), Some(8000));
        assert!(!agent.disagrees_with(&gateway(Some(12000), Some(3000), Some(8000))), "equal figures disagree on nothing");
        assert!(!agent.disagrees_with(&gateway(Some(12000), Some(3000), None)), "a figure the gateway does not know is not compared");
        assert!(!agent.disagrees_with(&Figures::default()), "nothing known on the gateway's side: nothing is compared");
        assert!(agent.disagrees_with(&gateway(Some(12001), Some(3000), Some(8000))), "one prompt token apart");
        assert!(agent.disagrees_with(&gateway(Some(12000), Some(2999), Some(8000))), "one completion token apart");
        assert!(agent.disagrees_with(&gateway(Some(12000), Some(3000), Some(8001))), "one cached token apart");
        assert!(agent.disagrees_with(&gateway(None, Some(3001), None)), "a single figure both sides know is enough");
        let line = disagreement_line(&agent, &gateway(Some(12001), Some(3000), Some(8000)));
        assert_eq!(line, "usage disagreement: the agent reported 12000 in, 3000 out, 8000 cached; the gateway's rows hold 12001 in, 3000 out, 8000 cached");
        assert_eq!(
            disagreement_event("developer", 2, &agent, &gateway(Some(12001), None, Some(8000))),
            json!({"round": 2, "role": "developer", "agent": {"input": 12000, "output": 3000, "cached": 8000}, "gateway": {"prompt": 12001, "completion": null, "cache_read": 8000}})
        );
    }

    #[test]
    fn the_record_keeps_the_route_names_the_moves_and_the_classes_of_the_answer() {
        let usage = json!({
            "sources": [{"route": "zai-a/glm-5.4", "calls": 3}, {"route": "zai-b/glm-5.4", "calls": 7}, {"route": "zai-b/glm-5.4", "calls": 1}, {"calls": 1}],
            "classes": {"succeeded": 10, "quota": 0},
            "moved_from": [{"from": "zai-a/glm-5.4", "why": "quota", "moves": 2}, {"from": "zai-a/glm-5.4", "why": "quota", "moves": 1}, {"why": "quota"}, {"from": "zai-c/glm-5.4", "why": "timed out", "moves": 1}]
        });
        assert_eq!(sources_of(&usage), ["zai-a/glm-5.4", "zai-b/glm-5.4"], "in order of first use, each once");
        assert_eq!(moved_from_of(&usage), [json!({"from": "zai-a/glm-5.4", "why": "quota"}), json!({"from": "zai-c/glm-5.4", "why": "timed out"})], "one entry per source left and why, without the count");
        assert_eq!(classes_of(&usage), Some(json!({"succeeded": 10, "quota": 0})));
        assert_eq!(sources_of(&Value::Null), Vec::<String>::new());
        assert_eq!(moved_from_of(&Value::Null), Vec::<Value>::new());
        assert_eq!(classes_of(&Value::Null), None, "an answer that names no classes is not given any");
    }

    #[test]
    fn a_turns_record_keeps_what_the_gateway_answered_and_says_when_it_measured_nothing() {
        let answered = json!({
            "prompt_tokens": 12000, "completion_tokens": 3000, "cache_read_tokens": 8000, "requests": 10,
            "sources": [{"route": "zai-b/glm-5.4"}], "moved_from": [{"from": "zai-a/glm-5.4", "why": "quota", "moves": 2}], "classes": {"succeeded": 10}
        });
        let record = turn_record("tok-1", Some(answered.clone()), Some(&answered));
        assert_eq!(
            record,
            json!({
                "token_id": "tok-1", "usage": answered,
                "sources": ["zai-b/glm-5.4"], "moved_from": [{"from": "zai-a/glm-5.4", "why": "quota"}], "classes": {"succeeded": 10}
            })
        );
        let unmeasured = json!({"requests": 2, "prompt_tokens": null, "completion_tokens": null, "cache_read_tokens": null, "sources": [{"route": "zai-b/glm-5.4"}], "classes": {"quota": 2}});
        let record = turn_record("tok-2", None, Some(&unmeasured));
        assert_eq!(record["usage"], Value::Null, "no measured figure: the usage is absent, never a zero: {record}");
        assert_eq!(record["usage_missing"], GATEWAY_USAGE_MISSING, "{record}");
        assert_eq!((record["sources"].clone(), record["classes"].clone()), (json!(["zai-b/glm-5.4"]), json!({"quota": 2})), "what the gateway did answer is still kept: {record}");
        let silent = turn_record("tok-3", None, None);
        assert_eq!(silent, json!({"token_id": "tok-3", "usage": null, "sources": [], "moved_from": [], "usage_missing": GATEWAY_USAGE_MISSING}), "a gateway that answered nothing: {silent}");
    }

    async fn a_transcript(path: &Path, calls: &[(i64, i64, i64, i64)]) {
        crate::transcript::create_transcript(path, "261214-GADg", Path::new("/nowhere")).await.unwrap();
        let mut text = std::fs::read_to_string(path).unwrap();
        let mut parent = Value::Null;
        for (at, input, output, cache_read) in calls {
            let mut reply = rpi_ai::types::AssistantMessage::empty(rpi_ai::types::Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", *at);
            reply.usage = rpi_ai::types::Usage { input: *input, output: *output, cache_read: *cache_read, ..rpi_ai::types::Usage::zero() };
            let line = serde_json::to_string(&json!({
                "kind": "entry", "lane": "main", "type": "message", "id": format!("a{at}"), "seq": at, "parentId": parent, "timestamp": at,
                "message": serde_json::to_value(AgentMessage::Assistant(Box::new(reply))).unwrap(),
            }))
            .unwrap();
            text.push_str(&line);
            text.push('\n');
            parent = json!(format!("a{at}"));
        }
        std::fs::write(path, text).unwrap();
    }

    #[tokio::test]
    async fn the_agents_own_usage_is_the_sum_of_the_assistant_messages_written_since_a_moment() {
        let dir = std::env::temp_dir().join(format!("sandbar-usage-figures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent-2.jsonl");
        a_transcript(&path, &[(1_000, 10, 1, 5), (2_000, 0, 0, 0), (3_000, 20, 2, 7), (4_000, 30, 3, 0)]).await;
        assert_eq!(agent_usage_since(&path, 0).await, Some(gateway(Some(72), Some(6), Some(12))), "every assistant message: 60 of fresh input and 12 read from the cache, and a call that reported nothing adds nothing");
        assert_eq!(agent_usage_since(&path, 3_000).await, Some(gateway(Some(57), Some(5), Some(7))), "only the messages written since the moment given");
        assert_eq!(agent_usage_since(&path, 9_000).await, None, "no assistant message since then: nothing is known, and no zero is invented");
        assert_eq!(agent_usage_since(&dir.join("agent-9.jsonl"), 0).await, None, "no transcript: nothing is known");
        let _ = std::fs::remove_dir_all(dir);
    }
}
