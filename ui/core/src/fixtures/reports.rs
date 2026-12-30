use super::*;

#[derive(Clone, PartialEq)]
pub struct Reports {
    pub answers: BTreeMap<&'static str, Option<(u16, Value)>>,
    pub usage: BTreeMap<String, Option<(u16, Value)>>,
}

impl Default for Reports {
    fn default() -> Self {
        let now = crate::state::now_ms() / 1000;
        Reports {
            usage: BTreeMap::new(),
            answers: BTreeMap::from([
                (
                    "health",
                    Some((
                        200,
                        json!({"now": now, "sources": [
                            {"source": "zai-a", "routes": [
                                {"route": "zai-a/deepseek-v4-flash", "state": "healthy", "marked_until": null, "failures_in_window": 0, "last_call": {"class": "succeeded", "status": 200, "at": now - 600}, "last_probe": null}
                            ]},
                            {"source": "zai-b", "routes": [
                                {"route": "zai-b/glm-5.4", "state": "marked", "marked_until": now + 120, "failures_in_window": 3, "last_call": {"class": "quota", "status": 429, "at": now - 900}, "last_probe": null},
                                {"route": "zai-b/glm-5.3-flash", "state": "probing", "marked_until": now - 60, "failures_in_window": 0, "last_call": null, "last_probe": {"class": "succeeded", "status": 200, "at": now - 30}}
                            ]}
                        ]}),
                    )),
                ),
                (
                    "usage",
                    Some((
                        200,
                        json!({"by": "source", "since": now - 86_400, "until": now, "buckets": [
                            {"key": "zai-a", "calls": 41, "classes": {"succeeded": 40, "quota": 1, "authentication": 0, "bad request": 0, "server error": 0, "timed out": 0, "transport": 0},
                             "prompt_tokens": 1190000, "completion_tokens": 21700, "cache_read_tokens": 1130000, "cache_write_tokens": null, "total_tokens": 1211700, "moved_calls": 1, "moves": 2},
                            {"key": "zai-b", "calls": 3, "classes": {}, "prompt_tokens": null, "completion_tokens": null, "cache_read_tokens": null, "cache_write_tokens": null, "total_tokens": null, "moved_calls": 0, "moves": 0}
                        ]}),
                    )),
                ),
                (
                    "latency",
                    Some((
                        200,
                        json!({"stall_s": 300, "since": now - 86_400, "until": now, "buckets": [
                            {"source": "zai-a", "model": "deepseek-v4-flash", "calls": 41, "streamed_calls": 40, "crossed_stall": 2, "crossed_share": 0.049,
                             "first_byte_ms": {"n": 40, "p50": 410, "p90": 2200, "p99": 5100, "max": 5100},
                             "latency_ms": {"n": 41, "p50": 1500, "p90": 6000, "p99": 312000, "max": 312000},
                             "longest_silence_ms": {"n": 40, "p50": 550, "p90": 900, "p99": 300400, "max": 300400}},
                            {"source": "zai-b", "model": "glm-5.4", "calls": 3, "streamed_calls": 3, "crossed_stall": 1, "crossed_share": 0.333,
                             "first_byte_ms": {"n": 3, "p50": 300100, "p90": 300100, "p99": 300100, "max": 300100},
                             "latency_ms": {"n": 3, "p50": 300100, "p90": 300100, "p99": 300100, "max": 300100},
                             "longest_silence_ms": {"n": 3, "p50": 1500, "p90": 300400, "p99": 300400, "max": 300400}}
                        ]}),
                    )),
                ),
            ]),
        }
    }
}

impl Fake {
    pub fn set_report(&self, name: &'static str, status: u16, body: Value) {
        self.state.lock().unwrap().reports.answers.insert(name, Some((status, body)));
    }

    pub fn remove_report(&self, name: &'static str) {
        self.state.lock().unwrap().reports.answers.insert(name, None);
    }

    pub fn set_usage(&self, task: &str, status: u16, body: Value) {
        self.state.lock().unwrap().reports.usage.insert(task.to_owned(), Some((status, body)));
    }
}

pub(super) fn answer(state: &State, req: &Request) -> Option<Answer> {
    let path = req.path.split_once('?').map(|(p, _)| p).unwrap_or(req.path.as_str());
    if let Some(task) = path.strip_prefix("/v1/tasks/").and_then(|rest| rest.strip_suffix("/usage")) {
        if req.method != "GET" {
            return Some((405, "application/json", json!({"error": "method-not-allowed", "message": format!("{} {path} answers GET only", req.method)}).to_string()));
        }
        return state.reports.usage.get(task).cloned().flatten().map(|(status, body)| (status, "application/json", body.to_string()));
    }
    let name = match path {
        "/v1/gateway/reports/health" => "health",
        "/v1/gateway/reports/usage" => "usage",
        "/v1/gateway/reports/latency" => "latency",
        _ => return None,
    };
    if req.method != "GET" {
        return Some((405, "application/json", json!({"error": "method-not-allowed", "message": format!("{} {path} answers GET only", req.method)}).to_string()));
    }
    state.reports.answers.get(name).cloned().flatten().map(|(status, body)| (status, "application/json", body.to_string()))
}
