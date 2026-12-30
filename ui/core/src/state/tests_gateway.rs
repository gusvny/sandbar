const NOW: i64 = 1_797_230_000;
const SINCE: i64 = NOW - 86_400;

fn health_json() -> Value {
    json!({"now": NOW, "sources": [
        {"source": "zai-a", "routes": [
            {"route": "zai-a/glm-5.4", "state": "healthy", "marked_until": null, "failures_in_window": 0, "last_call": {"class": "succeeded", "status": 200, "at": NOW - 100}, "last_probe": null},
            {"route": "zai-a/glm-5.3-flash", "state": "probing", "marked_until": NOW - 100, "failures_in_window": 0, "last_call": null, "last_probe": {"class": "quota", "status": 429, "at": NOW - 200}},
            {"route": "zai-a/mini", "state": "healthy", "marked_until": null, "failures_in_window": 0, "last_call": null, "last_probe": null}
        ]},
        {"source": "zai-b", "routes": [
            {"route": "zai-b/glm-5.4", "state": "marked", "marked_until": NOW + 180, "failures_in_window": 2, "last_call": {"class": "quota", "status": 429, "at": NOW - 300}, "last_probe": null}
        ]}
    ]})
}

fn usage_json() -> Value {
    json!({"by": "source", "since": SINCE, "until": NOW, "buckets": [
        {"key": "zai-a", "calls": 3, "classes": {"succeeded": 2, "quota": 1, "authentication": 0, "bad request": 0, "server error": 0, "timed out": 0, "transport": 0},
         "prompt_tokens": 120, "completion_tokens": 30, "cache_read_tokens": null, "cache_write_tokens": null, "total_tokens": 150, "moved_calls": 1, "moves": 2},
        {"key": "zai-b", "calls": 12, "classes": {}, "prompt_tokens": 1190000, "completion_tokens": 21700, "cache_read_tokens": 1130000, "cache_write_tokens": null, "total_tokens": 1211700, "moved_calls": 0, "moves": 0}
    ]})
}

fn latency_json() -> Value {
    json!({"stall_s": 300, "since": SINCE, "until": NOW, "buckets": [
        {"source": "zai-a", "model": "glm-5.4", "calls": 3, "streamed_calls": 2, "crossed_stall": 1, "crossed_share": 0.333,
         "first_byte_ms": {"n": 2, "p50": 410, "p90": 2200, "p99": 2200, "max": 2200},
         "latency_ms": {"n": 3, "p50": 1500, "p90": 6000, "p99": 300000, "max": 300000},
         "longest_silence_ms": {"n": 2, "p50": 550, "p90": 900, "p99": 900, "max": 900}},
        {"source": "zai-b", "model": "glm-5.3-flash", "calls": 2, "streamed_calls": 0, "crossed_stall": 0, "crossed_share": 0,
         "first_byte_ms": {"n": 0, "p50": null, "p90": null, "p99": null, "max": null},
         "latency_ms": {"n": 2, "p50": 6, "p90": 6.8, "p99": 6.98, "max": 7},
         "longest_silence_ms": {"n": 0, "p50": null, "p90": null, "p99": null, "max": null}}
    ]})
}

fn health() -> crate::gateway::HealthReport {
    serde_json::from_value(health_json()).unwrap()
}

fn usage() -> crate::gateway::UsageReport {
    serde_json::from_value(usage_json()).unwrap()
}

fn latency() -> crate::gateway::LatencyReport {
    serde_json::from_value(latency_json()).unwrap()
}

fn table(body: &crate::gateway::Body) -> &crate::gateway::Table {
    match body {
        crate::gateway::Body::Table(table) => table,
        other => panic!("a table, not {other:?}"),
    }
}

fn clock(secs: i64) -> String {
    strings::clock_secs(secs)
}

fn asks(fx: &[Effect]) -> usize {
    fx.iter().filter(|e| matches!(e, Effect::LoadGatewayHealth | Effect::LoadGatewayUsage(_) | Effect::LoadGatewayLatency)).count()
}

fn gateway_sheet() -> Sheet {
    Sheet::Settings { section: SettingsSection::Gateway }
}

fn loaded() -> AppState {
    let mut s = AppState::default();
    reduce(&mut s, Msg::StatusLoaded(Ok(serde_json::from_value(json!({"sandbar": "fake", "version": "0.2.0", "build": "dev", "temporal": {"reachable": true}, "gateway": {"reachable": true}})).unwrap()), "{\"temporal\":{\"reachable\":true}}".into()));
    reduce(&mut s, Msg::GatewayHealthLoaded(Ok(health())));
    reduce(&mut s, Msg::GatewayUsageLoaded(crate::gateway::Cut::Source, Ok(usage())));
    reduce(&mut s, Msg::GatewayLatencyLoaded(Ok(latency())));
    s
}

#[test]
fn the_gateway_section_shows_the_three_reports_and_the_steadiness_beside_them() {
    let s = loaded();
    let section = crate::gateway::section(&s, NOW * 1000);
    assert_eq!(section.blocks().map(|b| b.heading.as_str()).collect::<Vec<_>>(), ["Sources now", "Usage, the last 24 hours", "Latency, the last 24 hours · cut at the stall bound of 300 s"], "three blocks under the machine, the latency one naming the bound it was cut at");
    let machine = &section.machine;
    assert_eq!((machine.health.as_str(), machine.sentence.as_deref(), machine.version.as_str(), machine.retry), ("ok", None, "dev · 0.2.0", false), "the machine's health comes first, as the window already shows it");

    let sources = table(&section.sources.body);
    assert_eq!(sources.head, ["Route", "State", "Marked until", "Last call"]);
    assert_eq!(
        sources.rows,
        vec![
            vec!["zai-a/glm-5.4".to_owned(), "healthy".into(), "–".into(), format!("succeeded · {}", clock(NOW - 100))],
            vec!["zai-a/glm-5.3-flash".to_owned(), "probing".into(), clock(NOW - 100), "–".into()],
            vec!["zai-a/mini".to_owned(), "healthy".into(), "–".into(), "–".into()],
            vec!["zai-b/glm-5.4".to_owned(), "marked".into(), format!("{} · in 3 min", clock(NOW + 180)), format!("quota · {}", clock(NOW - 300))],
        ],
        "every route in the answer's order: its state, a standing mark's end as local time and as the time left, and the last call's class and time"
    );

    let usage = table(&section.usage.body);
    assert_eq!(usage.head, ["Key", "Calls", "Prompt", "Completion", "Cached", "Written", "Total", "Moved calls", "Moves"]);
    assert_eq!(
        usage.rows,
        vec![
            vec!["zai-a".to_owned(), "3".into(), "120".into(), "30".into(), "–".into(), "–".into(), "150".into(), "1".into(), "2".into()],
            vec!["zai-b".to_owned(), "12".into(), "1.19M".into(), "21.7k".into(), "1.13M".into(), "–".into(), "1.21M".into(), "0".into(), "0".into()],
        ],
        "a bucket's figures, and the dash for a sum nobody has"
    );

    let latency = table(&section.latency.body);
    assert_eq!(
        latency.groups,
        vec![
            crate::gateway::Group { name: "Source × model".into(), span: 1 },
            crate::gateway::Group { name: "Calls".into(), span: 1 },
            crate::gateway::Group { name: "First byte".into(), span: 3 },
            crate::gateway::Group { name: "Whole time".into(), span: 3 },
            crate::gateway::Group { name: "Longest silence".into(), span: 1 },
            crate::gateway::Group { name: "Crossed the bound".into(), span: 1 }
        ],
        "a heading row groups the percentile columns; every column is under one group"
    );
    assert_eq!(latency.head, ["", "", "p50", "p90", "p99", "p50", "p90", "p99", "p99", "calls · share"]);
    assert_eq!(
        latency.rows,
        vec![
            vec!["zai-a/glm-5.4".to_owned(), "3".into(), "410 ms".into(), "2.2 s".into(), "2.2 s".into(), "1.5 s".into(), "6 s".into(), "5 m".into(), "900 ms".into(), "1 · 33.3%".into()],
            vec!["zai-b/glm-5.3-flash".to_owned(), "2".into(), "–".into(), "–".into(), "–".into(), "6 ms".into(), "6.8 ms".into(), "6.98 ms".into(), "–".into(), "0 · 0%".into()],
        ],
        "first byte, whole time and the longest silence as true percentiles; the dash for one nobody measured; the calls that crossed with their share; no average anywhere"
    );
    assert!(latency.rows.iter().flatten().all(|cell| !cell.contains("avg")), "no average is shown");
}

#[test]
fn a_refused_or_unreachable_report_is_shown_as_such() {
    let m = MockServer::start(move |req| match req.path.split('?').next().unwrap_or("") {
        "/v1/gateway/reports/health" => (200, "application/json", health_json().to_string()),
        "/v1/gateway/reports/usage" => (400, "application/json", r#"{"error":{"message":"unknown parameter","type":"gateway_error"}}"#.into()),
        "/v1/gateway/reports/latency" => (502, "application/json", r#"{"error":"gateway reports unreachable"}"#.into()),
        _ => (404, "application/json", r#"{"error":"no-such-route","message":"no such route"}"#.into()),
    });
    let client = Client::new(format!("http://{}/v1", m.addr()));
    let mut s = AppState::default();
    let fx = reduce(&mut s, Msg::OpenSheet(gateway_sheet()));
    assert_eq!(asks(&fx), 3);
    for e in fx {
        let cfg = s.cfg.clone();
        reduce(&mut s, perform(&e, &client, std::path::Path::new("unused.json"), &cfg, &mut |_| {}));
    }
    let section = crate::gateway::section(&s, NOW * 1000);
    assert!(matches!(section.sources.body, crate::gateway::Body::Table(_)), "the report that came back is drawn");
    assert_eq!(section.usage.body, crate::gateway::Body::Failed("unknown parameter".into()), "a 400 is the gateway's own error text, where the table would be");
    assert_eq!(section.latency.body, crate::gateway::Body::Failed("gateway reports unreachable".into()), "a 502 is the control plane's sentence");
    assert_eq!(section.latency.heading, "Latency, the last 24 hours", "a block that could not be read names no bound");
    assert!(!matches!(section.usage.body, crate::gateway::Body::Table(_)) && !matches!(section.latency.body, crate::gateway::Body::Table(_)), "no table stands in for a failure");

    let m = MockServer::start(|_| (404, "application/json", r#"{"error":"no-such-route","message":"GET /v1/gateway/reports/health"}"#.into()));
    let client = Client::new(format!("http://{}/v1", m.addr()));
    let mut s = AppState::default();
    let fx = reduce(&mut s, Msg::OpenSheet(gateway_sheet()));
    for e in fx {
        let cfg = s.cfg.clone();
        reduce(&mut s, perform(&e, &client, std::path::Path::new("unused.json"), &cfg, &mut |_| {}));
    }
    let section = crate::gateway::section(&s, NOW * 1000);
    assert_eq!(section.sources.body, crate::gateway::Body::Failed("GET /v1/gateway/reports/health".into()), "an older control plane without the routes says so in the block");
}

#[test]
fn the_reports_are_asked_when_the_section_opens_and_on_the_windows_refresh_and_never_otherwise() {
    let mut s = AppState::default();
    assert_eq!(asks(&reduce(&mut s, Msg::Start)), 0);
    assert_eq!(asks(&reduce(&mut s, Msg::Tick)), 0, "the section is closed: a refresh asks nothing");
    assert_eq!(asks(&reduce(&mut s, Msg::OpenSheet(Sheet::Settings { section: SettingsSection::Models }))), 0, "another section asks nothing");
    let fx = reduce(&mut s, Msg::SettingsSection(SettingsSection::Gateway));
    assert_eq!(fx, vec![Effect::LoadGatewayHealth, Effect::LoadGatewayUsage(crate::gateway::Cut::Source), Effect::LoadGatewayLatency], "the section opens on the three reports, cut by source");
    assert!(matches!(s.gateway.health, crate::gateway::Report::Reading) && matches!(s.gateway.usage, crate::gateway::Report::Reading) && matches!(s.gateway.latency, crate::gateway::Report::Reading));
    let section = crate::gateway::section(&s, NOW * 1000);
    assert!(matches!(section.sources.body, crate::gateway::Body::Reading) && matches!(section.usage.body, crate::gateway::Body::Reading) && matches!(section.latency.body, crate::gateway::Body::Reading), "while they are read, no empty table pretends nothing happened: {:?} {:?} {:?}", section.sources.body, section.usage.body, section.latency.body);
    assert_eq!(asks(&reduce(&mut s, Msg::Tick)), 3, "the window's refresh asks again while the section is open");
    let fx = reduce(&mut s, Msg::SettingsSection(SettingsSection::Models));
    assert_eq!(asks(&fx), 0, "leaving the section asks nothing");
    assert_eq!(asks(&reduce(&mut s, Msg::Tick)), 0, "…and a refresh with the section closed asks nothing");
    assert_eq!(asks(&reduce(&mut s, Msg::EventsLoaded(Ok(EventsPage::default())))), 0, "nothing is polled: no event answer asks for them");
    let fx = reduce(&mut s, Msg::OpenSheet(gateway_sheet()));
    assert_eq!(asks(&fx), 3, "the sheet opened on the section asks at once");
    let fx = reduce(&mut s, Msg::CloseSheet);
    assert_eq!(asks(&fx), 0);
    assert_eq!(asks(&reduce(&mut s, Msg::Tick)), 0);
}

#[test]
fn a_cut_switch_asks_for_that_cut_alone_and_an_answer_for_the_cut_left_is_dropped() {
    let mut s = AppState::default();
    reduce(&mut s, Msg::OpenSheet(gateway_sheet()));
    reduce(&mut s, Msg::GatewayUsageLoaded(crate::gateway::Cut::Source, Ok(usage())));
    assert!(s.gateway.usage.read().is_some());
    let fx = reduce(&mut s, Msg::GatewayCut(crate::gateway::Cut::Bot));
    assert_eq!(fx, vec![Effect::LoadGatewayUsage(crate::gateway::Cut::Bot)], "only the usage report depends on the cut");
    assert_eq!(s.gateway.cut, crate::gateway::Cut::Bot);
    assert!(matches!(s.gateway.usage, crate::gateway::Report::Reading), "the table of the cut left does not stand in for the new one's");
    assert!(!s.unchanged);
    assert!(reduce(&mut s, Msg::GatewayCut(crate::gateway::Cut::Bot)).is_empty() && s.unchanged, "the cut already chosen asks nothing");
    reduce(&mut s, Msg::GatewayUsageLoaded(crate::gateway::Cut::Source, Ok(usage())));
    assert!(matches!(s.gateway.usage, crate::gateway::Report::Reading), "a late answer for the cut left is dropped");
    assert!(s.unchanged);
    reduce(&mut s, Msg::GatewayUsageLoaded(crate::gateway::Cut::Bot, Ok(usage())));
    assert!(s.gateway.usage.read().is_some() && !s.unchanged);
}

#[test]
fn an_answer_that_shows_what_was_shown_asks_the_window_for_no_frame() {
    let mut s = AppState::default();
    reduce(&mut s, Msg::GatewayHealthLoaded(Ok(health())));
    assert!(!s.unchanged, "the first answer is a change");
    reduce(&mut s, Msg::GatewayHealthLoaded(Ok(health())));
    assert!(s.unchanged, "the same routes ask for no frame");
    let mut later = health();
    later.now += 12;
    reduce(&mut s, Msg::GatewayHealthLoaded(Ok(later)));
    assert!(s.unchanged, "the report's own clock is not on screen");
    let mut lapsed = health();
    lapsed.sources[1].routes[0].state = "probing".into();
    reduce(&mut s, Msg::GatewayHealthLoaded(Ok(lapsed)));
    assert!(!s.unchanged, "a route that moved on is drawn");
    reduce(&mut s, Msg::GatewayUsageLoaded(crate::gateway::Cut::Source, Ok(usage())));
    assert!(!s.unchanged);
    let mut next = usage();
    next.since += 12;
    next.until += 12;
    reduce(&mut s, Msg::GatewayUsageLoaded(crate::gateway::Cut::Source, Ok(next)));
    assert!(s.unchanged, "the window moved on over the same buckets: nothing on screen changed");
    let refused = || ApiError::Refused { status: 502, code: "gateway reports unreachable".into(), message: "gateway reports unreachable".into() };
    reduce(&mut s, Msg::GatewayLatencyLoaded(Err(refused())));
    assert!(!s.unchanged, "a failure the first time is a change");
    reduce(&mut s, Msg::GatewayLatencyLoaded(Err(refused())));
    assert!(s.unchanged, "the same refusal again is nothing new");
    reduce(&mut s, Msg::GatewayLatencyLoaded(Ok(latency())));
    assert!(!s.unchanged, "the report coming back replaces the failure");
    let mut other_bound = latency();
    other_bound.stall_s = 240;
    reduce(&mut s, Msg::GatewayLatencyLoaded(Ok(other_bound)));
    assert!(!s.unchanged, "the heading names the bound, so a new bound is drawn");
}

#[test]
fn the_machine_block_says_degraded_and_unreachable_as_the_window_does() {
    let mut s = AppState::default();
    let section = crate::gateway::section(&s, 0);
    assert_eq!((section.machine.health.as_str(), section.machine.retry), ("not answered yet", false), "no status yet: nothing is guessed");
    reduce(&mut s, Msg::StatusLoaded(Ok(serde_json::from_value(json!({"version": "0.2.0", "build": "release", "temporal": {"reachable": false}, "gateway": {"reachable": true}})).unwrap()), "{\"temporal\":{\"reachable\":false}}".into()));
    let section = crate::gateway::section(&s, 0);
    assert_eq!((section.machine.health.as_str(), section.machine.sentence.as_deref(), section.machine.version.as_str(), section.machine.retry), ("degraded", Some(strings::t("health.degraded")), "0.2.0", true));
    assert!(section.machine.advice.is_none() && section.machine.raw.is_none(), "the details are folded until asked for");
    reduce(&mut s, Msg::ToggleHealthDetails);
    let section = crate::gateway::section(&s, 0);
    assert_eq!((section.machine.advice.as_deref(), section.machine.raw.as_deref()), (Some(strings::t("health.fix")), Some("{\"temporal\":{\"reachable\":false}}")), "what the notice already draws: the advice and the raw status");
    reduce(&mut s, Msg::StatusLoaded(Err(ApiError::Unreachable("refused".into())), String::new()));
    let section = crate::gateway::section(&s, 0);
    assert_eq!((section.machine.health.as_str(), section.machine.sentence.as_deref(), section.machine.retry), ("unreachable", Some(strings::t("health.unreachable")), true));
    assert_eq!((section.machine.advice.as_deref(), section.machine.raw.as_deref()), (Some(strings::t("health.fix")), None), "no raw status was kept from the answer that did not come");
}
