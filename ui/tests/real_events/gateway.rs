fn report_requests(h: &mut Harness) -> Vec<String> {
    h.fake.requests().into_iter().filter(|r| r.contains("/v1/gateway/reports/")).collect()
}

fn window_of(request: &str) -> i64 {
    let number = |name: &str| request.split(['?', '&']).find_map(|piece| piece.strip_prefix(name).and_then(|v| v.parse::<i64>().ok())).unwrap_or(0);
    number("until=") - number("since=")
}

#[gpui::test]
fn the_gateway_section_opens_from_the_settings_sections(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "gateway-section", W, H);
    assert!(report_requests(&mut h).is_empty(), "the window's start asks nothing of the gateway's reports: {:?}", h.fake.requests());
    h.click("open-settings");
    assert!(h.has_text(strings::t("settings.title")), "Settings is open:\n{}", h.text_snapshot());
    assert!(report_requests(&mut h).is_empty(), "the Appearance section asks nothing: {:?}", report_requests(&mut h));

    h.click("settings-seg-settings.gateway");
    let asked = report_requests(&mut h);
    assert_eq!(asked.len(), 3, "the section opens on the three reports: {asked:?}");
    let usage = asked.iter().find(|r| r.contains("/usage?")).expect("the usage report");
    let latency = asked.iter().find(|r| r.contains("/latency?")).expect("the latency report");
    assert!(asked.iter().any(|r| r == "GET /v1/gateway/reports/health"), "health takes no parameter: {asked:?}");
    assert!(usage.starts_with("GET /v1/gateway/reports/usage?by=source&since=") && usage.contains("&until="), "usage is cut by source over the window: {usage}");
    assert!(latency.starts_with("GET /v1/gateway/reports/latency?since=") && !latency.contains("stall_s"), "latency names no bound: the control plane supplies it: {latency}");
    assert_eq!((window_of(usage), window_of(latency)), (86_400, 86_400), "the window is the last 24 hours");
    let until = latency.split(['?', '&']).find_map(|piece| piece.strip_prefix("until=")).and_then(|v| v.parse::<i64>().ok()).expect("until");
    assert_eq!(until, sandbar_ui_core::fixtures::held_now_ms().expect("the test's clock") / 1000, "until is now");

    let texts = h.texts();
    for word in [strings::t("settings.gateway.machine"), strings::t("settings.gateway.health_ok"), strings::t("settings.gateway.sources"), "zai-b/glm-5.4", "zai-b/glm-5.3-flash", "zai-a/deepseek-v4-flash", strings::t("settings.gateway.usage"), "zai-a", "41", "1.19M", strings::t("settings.gateway.dash"), "410 ms", "5.1 s", "5 m", "2 · 4.9%", "1 · 33.3%"] {
        assert!(texts.iter().any(|t| t == word), "the section shows {word:?}:\n{}", h.text_snapshot());
    }
    let heading = strings::tf("settings.gateway.latency_bound", &[("s", "300")]);
    assert!(texts.iter().any(|t| *t == heading), "the latency block names the bound it was cut at:\n{}", h.text_snapshot());
    let machine = h.text_bounds(strings::t("settings.gateway.machine")).expect("the machine's heading");
    let sources = h.text_bounds(strings::t("settings.gateway.sources")).expect("the sources' heading");
    let latency_heading = h.text_bounds(&heading).expect("the latency's heading");
    assert!(machine.top() < sources.top() && sources.top() < latency_heading.top(), "the machine, the sources, then the reports below: {machine:?} {sources:?} {latency_heading:?}");

    h.click("gateway-cut-bot");
    let asked = report_requests(&mut h);
    assert_eq!(asked.len(), 4, "a cut asks for the usage report alone: {asked:?}");
    assert!(asked[3].starts_with("GET /v1/gateway/reports/usage?by=bot&since="), "cut by bot: {}", asked[3]);

    h.click("settings-seg-settings.models");
    h.tick();
    assert_eq!(report_requests(&mut h).len(), 4, "another section asks nothing, and the window's refresh with the section closed asks nothing: {:?}", report_requests(&mut h));
    assert!(h.has_text("deepseek-v4-flash") && !h.has_text("Sources now"), "the Models section replaced it:\n{}", h.text_snapshot());

    h.fake.set_report("usage", 400, json!({"error": {"message": "unknown parameter", "type": "gateway_error"}}));
    h.fake.set_report("latency", 502, json!({"error": "gateway reports unreachable"}));
    h.click("settings-seg-settings.gateway");
    assert_eq!(report_requests(&mut h).len(), 7, "opening the section again asks again");
    assert!(h.has_text("unknown parameter") && h.has_text("gateway reports unreachable"), "a refused and an unreachable report say so in their blocks:\n{}", h.text_snapshot());
    assert!(!h.has_text("1.19M"), "no usage table stands in for the refusal:\n{}", h.text_snapshot());
    assert!(!h.has_text(&heading), "…and no latency table either, so no bound is named:\n{}", h.text_snapshot());
    assert!(h.has_text("zai-b/glm-5.4"), "the report that could be read is still drawn:\n{}", h.text_snapshot());

    h.tick();
    assert_eq!(report_requests(&mut h).len(), 10, "the window's refresh asks the three reports again while the section is open");
    assert!(h.has_text("unknown parameter") && h.has_text("zai-b/glm-5.4"), "the failures and the good report are as they were:\n{}", h.text_snapshot());

    h.dispatch(Msg::CloseSheet);
    assert!(!h.has_text(strings::t("settings.gateway.machine")), "the sheet closed:\n{}", h.text_snapshot());
    h.tick();
    assert_eq!(report_requests(&mut h).len(), 10, "a closed section is not asked again");
}
