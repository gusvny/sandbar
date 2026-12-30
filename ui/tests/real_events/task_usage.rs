fn a_usage(buckets: Vec<serde_json::Value>) -> serde_json::Value {
    json!({
        "task": "t-running", "cap": 20_000_000, "now": "2026-12-22T10:30:00Z",
        "buckets": buckets,
        "total": {"calls": 302, "prompt": 51_601_000, "cached": 48_765_000, "uncached": 2_836_000, "completion": 200_010, "max_prompt": 25_000_000}
    })
}

fn bucket(step: &str, round: Option<i64>, calls: i64, prompt: i64, cached: i64, completion: i64, max_prompt: Option<i64>, running: bool, over_cap: bool) -> serde_json::Value {
    json!({"step": step, "round": round, "models": ["zai-a/glm-5.4"], "calls": calls, "prompt": prompt, "cached": cached, "uncached": prompt - cached, "completion": completion, "max_prompt": max_prompt, "started_at": null, "ended_at": null, "running": running, "over_cap": over_cap})
}

const R1_AGENT: &str = "Round 1 · agent · 252 calls · 30.20M in (97% cached, 906.0k uncached) · 125.0k out · max 174.0k";
const R1_REVIEW: &str = "Review round 1 · 3 calls · 900.0k in (0% cached, 900.0k uncached) · 2.0k out";
const R2_AGENT: &str = "Round 2 · agent · 45 calls · 20.50M in (95% cached, 1.03M uncached) · 73.0k out · max 180.0k · so far · over the cap";
const OTHER: &str = "Outside the rounds · 2 calls · 1.0k in (100% cached, 0 uncached) · 10 out · max 600";
const TOTAL: &str = "Total · 302 calls · 51.60M in (95% cached, 2.84M uncached) · 200.0k out · max 25.00M";

#[gpui::test]
fn the_task_page_shows_one_token_use_line_per_round_from_the_control_plane_and_marks_a_round_over_the_cap(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-usage", W, H);
    h.fake.set_usage(
        "t-running",
        200,
        a_usage(vec![
            bucket("agent", Some(1), 252, 30_200_000, 29_294_000, 125_000, Some(174_000), false, false),
            bucket("review", Some(1), 3, 900_000, 0, 2_000, None, false, false),
            bucket("agent", Some(2), 45, 20_500_000, 19_470_000, 73_000, Some(180_000), true, true),
            bucket("other", None, 2, 1000, 1000, 10, Some(600), false, false),
        ]),
    );
    open_running_task(&mut h);

    let heading = h.bounds("task-usage");
    let activity = h.bounds("task-activity");
    assert!(heading.top() >= activity.bottom(), "the token use sits under the Activity rows: {heading:?} {activity:?}");
    assert!(h.has_text("Token use"), "the group is named:\n{}", h.text_snapshot());
    let mut last = heading;
    for line in [R1_AGENT, R1_REVIEW, R2_AGENT, OTHER, TOTAL] {
        let at = h.text_bounds(line).unwrap_or_else(|| panic!("the page says {line:?}:\n{}", h.text_snapshot()));
        assert!(at.top() >= last.bottom() - px(1.), "{line:?} comes under the line before it: {at:?} {last:?}");
        last = at;
    }
    let over = h.text_bounds("over the cap").expect("the round over the cap is marked in plain words");
    let line = h.text_bounds(R2_AGENT).unwrap();
    assert!(over.left() >= line.left() && over.right() <= line.right() + px(1.), "the mark ends its round's line: {over:?} {line:?}");
    assert!(!h.has_text("Round 2 · review"), "no bucket, no line: the page draws what the answer holds and nothing it does not");
    assert!(h.fake.requests().iter().any(|r| r == "GET /v1/tasks/t-running/usage"), "the lines come from the control plane's usage answer: {:?}", h.fake.requests());
}

#[gpui::test]
fn the_task_page_shows_no_token_use_when_the_control_plane_answered_no_rows_or_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "task-usage-none", W, H);
    h.fake.set_usage("t-waiting", 200, json!({"task": "t-waiting", "cap": 20_000_000, "now": "2026-12-22T10:30:00Z", "buckets": [], "total": {"calls": 0, "prompt": 0, "cached": 0, "uncached": 0, "completion": 0, "max_prompt": null}}));
    open_running_task(&mut h);
    assert!(h.fake.requests().iter().any(|r| r == "GET /v1/tasks/t-running/usage"), "the page asks for the running task's usage: {:?}", h.fake.requests());
    assert!(h.bounds_or_none("task-usage").is_none() && !h.has_text("Token use"), "a control plane without the route answers 404, and the page shows no token use:\n{}", h.text_snapshot());

    open_waiting_task(&mut h);
    assert!(h.fake.requests().iter().any(|r| r == "GET /v1/tasks/t-waiting/usage"), "the page asks for the waiting task's usage too: {:?}", h.fake.requests());
    assert!(h.bounds_or_none("task-usage").is_none() && !h.has_text("Token use"), "an answer with no rows draws no group, no line and no total:\n{}", h.text_snapshot());
    assert!(!h.painted().iter().any(|p| p.text.contains("uncached")), "no figure of the task's own counters stands in for the gateway's: {}", h.text_snapshot());
}
