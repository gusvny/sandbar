    use super::*;

    const BY_MESSAGE: &str = "by is required and one of source, model, class, project, task, bot, session";
    const SINCE: i64 = 1_797_143_600;
    const UNTIL: i64 = 1_797_230_000;
    const MARKED_UNTIL: i64 = 1_797_230_180;
    const UNREACHABLE: &str = r#"{"error":"gateway reports unreachable"}"#;

    type Ask = (String, String, Option<String>);

    #[derive(Clone, Default)]
    struct Asked(Arc<std::sync::Mutex<Vec<Ask>>>);

    impl Asked {
        fn take(&self) -> Vec<Ask> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    #[derive(Clone, Default)]
    struct FakeGateway {
        asked: Asked,
        answers: Arc<std::sync::Mutex<BTreeMap<String, (StatusCode, Value)>>>,
    }

    async fn gw_answer(State(st): State<FakeGateway>, req: Request) -> Response {
        let method = req.method().as_str().to_owned();
        let path = req.uri().path().to_owned();
        let query = req.uri().query().map(str::to_owned);
        st.asked.0.lock().unwrap().push((method.clone(), path.clone(), query.clone()));
        if method != "GET" {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        if let Some(body) = refused(path.as_str(), query.as_deref()) {
            return (StatusCode::BAD_REQUEST, Json(body)).into_response();
        }
        let answers = st.answers.lock().unwrap();
        match answers.get(&path) {
            Some((status, body)) => (*status, Json(body.clone())).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }

    fn a_gateway_error(message: &str) -> Value {
        json!({"error": {"message": message, "type": "gateway_error"}})
    }

    fn refused(path: &str, query: Option<&str>) -> Option<Value> {
        let named: &[&str] = match path {
            "/admin/reports/health" => &[],
            "/admin/reports/usage" => &["by", "since", "until"],
            "/admin/reports/latency" => &["stall_s", "since", "until"],
            _ => return None,
        };
        let parameters: Vec<(&str, &str)> = query.unwrap_or_default().split('&').filter(|piece| !piece.is_empty()).map(|piece| piece.split_once('=').unwrap_or((piece, ""))).collect();
        if parameters.iter().any(|(name, _)| !named.contains(name)) {
            return Some(a_gateway_error("unknown parameter"));
        }
        let cuts = ["source", "model", "class", "project", "task", "bot", "session"];
        if path == "/admin/reports/usage" && !parameters.iter().any(|(name, value)| *name == "by" && cuts.contains(value)) {
            return Some(a_gateway_error(BY_MESSAGE));
        }
        None
    }

    async fn a_fake_gateway(answers: BTreeMap<String, (StatusCode, Value)>) -> (FakeGateway, String) {
        let fake = FakeGateway { asked: Asked::default(), answers: Arc::new(std::sync::Mutex::new(answers)) };
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().fallback(gw_answer).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (fake, url)
    }

    fn a_route(route: &str, state: &str, marked_until: Option<i64>) -> Value {
        json!({"route": route, "state": state, "marked_until": marked_until, "failures_in_window": 0, "last_call": null, "last_probe": null})
    }

    fn fixed_reports() -> BTreeMap<String, (StatusCode, Value)> {
        BTreeMap::from([
            (
                "/admin/reports/health".to_owned(),
                (
                    StatusCode::OK,
                    json!({"now": UNTIL, "sources": [
                        {"source": "zai-a", "routes": [a_route("zai-a/glm-5.4", "healthy", None), a_route("zai-a/glm-5.3-flash", "probing", Some(MARKED_UNTIL)), a_route("zai-a/mini", "healthy", None)]},
                        {"source": "zai-b", "routes": [a_route("zai-b/glm-5.4", "marked", Some(MARKED_UNTIL))]},
                        {"source": "zai-c", "routes": [a_route("zai-c/only-probing", "probing", Some(MARKED_UNTIL)), a_route("zai-c/mini", "probing", Some(MARKED_UNTIL))]}
                    ]}),
                ),
            ),
            (
                "/admin/reports/usage".to_owned(),
                (
                    StatusCode::OK,
                    json!({"by": "source", "since": SINCE, "until": UNTIL, "buckets": [
                        {"key": "zai-a", "calls": 3, "classes": {"succeeded": 2, "quota": 1, "authentication": 0, "bad request": 0, "server error": 0, "timed out": 0, "transport": 0},
                         "prompt_tokens": 120, "completion_tokens": 30, "cache_read_tokens": null, "cache_write_tokens": null, "total_tokens": 150, "moved_calls": 1, "moves": 1}
                    ]}),
                ),
            ),
            (
                "/admin/reports/latency".to_owned(),
                (
                    StatusCode::OK,
                    json!({"stall_s": 300, "since": SINCE, "until": UNTIL, "buckets": [
                        {"source": "zai-a", "model": "glm-5.4", "calls": 3, "streamed_calls": 2, "crossed_stall": 0, "crossed_share": 0,
                         "first_byte_ms": {"n": 2, "p50": 410, "p90": 2200, "p99": 2200, "max": 2200},
                         "latency_ms": {"n": 3, "p50": 1500, "p90": 6000, "p99": 6000, "max": 6000},
                         "longest_silence_ms": {"n": 2, "p50": 550, "p90": 900, "p99": 900, "max": 900}}
                    ]}),
                ),
            ),
            (
                "/v1/models".to_owned(),
                (
                    StatusCode::OK,
                    json!({"object": "list", "data": [
                        {"id": "zai-a/glm-5.4", "object": "model", "owned_by": "zai-a", "vision": true},
                        {"id": "zai-a/glm-5.3-flash", "object": "model", "owned_by": "zai-a", "vision": false},
                        {"id": "zai-a/mini", "object": "model", "owned_by": "zai-a", "vision": false},
                        {"id": "zai-b/glm-5.4", "object": "model", "owned_by": "zai-b", "vision": true},
                        {"id": "glm-5.4", "object": "model", "owned_by": "zai-a", "vision": true, "resolves_to": ["zai-a", "zai-b"]},
                        {"id": "glm-5.3-flash", "object": "model", "owned_by": "zai-a", "vision": false, "resolves_to": ["zai-a"]},
                        {"id": "only-probing", "object": "model", "owned_by": "zai-c", "vision": false, "resolves_to": ["zai-c"]},
                        {"id": "mini", "object": "model", "owned_by": "zai-a", "vision": false, "resolves_to": ["zai-a", "zai-c"]}
                    ]}),
                ),
            ),
        ])
    }

    pub(super) async fn served(state: Arc<ApiState>) -> String {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        base
    }

    async fn call(base: &str, method: axum::http::Method, target: &str) -> (StatusCode, String) {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let r = http.request(method, format!("{base}{target}")).send().await.unwrap();
        (r.status(), r.text().await.unwrap())
    }

    pub(super) async fn get(base: &str, target: &str) -> (StatusCode, String) {
        call(base, axum::http::Method::GET, target).await
    }

    fn a_registered_project(tag: &str, workflows: &str) -> (PathBuf, Store) {
        let d = crate::test_dir(tag);
        let ws = d.join("ws");
        let repo = ws.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(
            repo.join("sandbar.project"),
            format!("version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n{workflows}"),
        )
        .unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        (d, store)
    }

    #[tokio::test]
    async fn a_report_is_forwarded_with_its_fixed_parameters_and_a_refusal_passes_through() {
        let (fake, url) = a_fake_gateway(fixed_reports()).await;
        let d = crate::test_dir("api-reports-forwarded");
        let store = Store::open(&d).unwrap();
        let base = served(an_api_state(&d, store, &url).await).await;
        let usage = format!("by=project&since={SINCE}&until={UNTIL}");
        let no_cut = format!("by=caller&since={SINCE}&until={UNTIL}");
        let latency = format!("stall_s=45&since={SINCE}&until={UNTIL}");
        let cases: Vec<(&str, String, StatusCode, Option<String>)> = vec![
            ("health", String::new(), StatusCode::OK, None),
            ("health", "?sql=1".to_owned(), StatusCode::BAD_REQUEST, Some("sql=1".to_owned())),
            ("usage", format!("?{usage}"), StatusCode::OK, Some(usage.clone())),
            ("usage", "?by=source&sql=select".to_owned(), StatusCode::BAD_REQUEST, Some("by=source&sql=select".to_owned())),
            ("usage", format!("?{no_cut}"), StatusCode::BAD_REQUEST, Some(no_cut.clone())),
            ("latency", format!("?{latency}"), StatusCode::OK, Some(latency.clone())),
            ("latency", "?q=1".to_owned(), StatusCode::BAD_REQUEST, Some("q=1&stall_s=300".to_owned())),
        ];
        for (report, query, status, gateway_query) in &cases {
            let gateway_target = format!("/admin/reports/{report}{query}");
            let control_target = format!("/v1/gateway/reports/{report}{query}");
            let direct = get(&url, &gateway_target).await;
            assert_eq!(direct.0, *status, "the fake gateway answers {gateway_target} as the gateway would: {}", direct.1);
            fake.asked.take();
            let forwarded = get(&base, &control_target).await;
            assert_eq!(forwarded, direct, "{control_target}: the gateway's status and body come back unchanged");
            let asks = fake.asked.take();
            assert_eq!(asks.len(), 1, "{control_target}: one call asks the gateway once");
            let (method, path, asked) = &asks[0];
            assert_eq!((method.as_str(), path.as_str(), asked.as_deref()), ("GET", format!("/admin/reports/{report}").as_str(), gateway_query.as_deref()), "{control_target}: the gateway receives the caller's path and query byte for byte, with the bound appended where the latency report names none");
        }
        fake.asked.take();
        get(&base, "/v1/gateway/reports/health").await;
        get(&base, "/v1/gateway/reports/health").await;
        assert_eq!(fake.asked.take().len(), 2, "nothing is cached: every call asks the gateway, because health is now");
        for report in ["health", "usage", "latency"] {
            let target = format!("/v1/gateway/reports/{report}");
            for method in [axum::http::Method::POST, axum::http::Method::PUT, axum::http::Method::PATCH, axum::http::Method::DELETE] {
                let (status, _) = call(&base, method.clone(), &target).await;
                assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {target}: a report answers GET only");
            }
            assert!(fake.asked.take().is_empty(), "{target}: a refused method never reaches the gateway");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn the_latency_report_is_cut_at_the_projects_own_stall_bound_when_the_caller_names_none() {
        let (fake, url) = a_fake_gateway(fixed_reports()).await;
        let quickdev = "[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n";
        for (tag, workflows, bound) in [
            ("declares", format!("{quickdev}agent_stall_s = 240\n"), 240),
            ("declares-none", quickdev.to_owned(), 300),
            ("declares-two", format!("[workflows.merge]\ndefinition = \"builtin.merge\"\nagent_stall_s = 240\n\n{quickdev}agent_stall_s = 120\n"), 120),
        ] {
            let (d, store) = a_registered_project(&format!("api-reports-stall-{tag}"), &workflows);
            let base = served(an_api_state(&d, store, &url).await).await;
            for (asked, expected) in [
                ("/v1/gateway/reports/latency".to_owned(), format!("stall_s={bound}")),
                (format!("/v1/gateway/reports/latency?since={SINCE}&until={UNTIL}"), format!("since={SINCE}&until={UNTIL}&stall_s={bound}")),
                (format!("/v1/gateway/reports/latency?stall_s=45&since={SINCE}"), format!("stall_s=45&since={SINCE}")),
            ] {
                fake.asked.take();
                let (status, _) = get(&base, &asked).await;
                assert_eq!(status, StatusCode::OK, "{asked}");
                let asks = fake.asked.take();
                assert_eq!(asks.len(), 1, "{asked}");
                assert_eq!((asks[0].1.as_str(), asks[0].2.as_deref()), ("/admin/reports/latency", Some(expected.as_str())), "{asked}: the gateway is asked with the project's own bound when the caller names none, and with the caller's when one is named");
            }
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[tokio::test]
    async fn an_unreachable_gateway_answers_502_for_every_report() {
        let paths = [
            "/v1/gateway/reports/health",
            &format!("/v1/gateway/reports/usage?by=project&since={SINCE}&until={UNTIL}"),
            &format!("/v1/gateway/reports/latency?since={SINCE}&until={UNTIL}"),
        ];
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let down = listener.local_addr().unwrap().to_string();
        drop(listener);
        let d = crate::test_dir("api-reports-unreachable");
        let store = Store::open(&d).unwrap();
        let base = served(an_api_state(&d, store, &format!("http://{down}")).await).await;
        for path in paths {
            let (status, text) = get(&base, path).await;
            assert_eq!(status, StatusCode::BAD_GATEWAY, "{path}: the gateway is down");
            assert_eq!(text, UNREACHABLE, "{path}: the gateway is down");
        }
        let failing = fixed_reports().into_iter().map(|(path, _)| (path, (StatusCode::INTERNAL_SERVER_ERROR, json!({"error": {"message": "the store is locked", "type": "gateway_error"}})))).collect();
        let (_fake, url) = a_fake_gateway(failing).await;
        let base = served(an_api_state(&d, Store::open(&d).unwrap(), &url).await).await;
        for path in paths {
            let (status, text) = get(&base, path).await;
            assert_eq!(status, StatusCode::BAD_GATEWAY, "{path}: the gateway answered 5xx");
            assert_eq!(text, UNREACHABLE, "{path}: the gateway answered 5xx");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn each_model_carries_the_health_of_its_sources() {
        let (fake, url) = a_fake_gateway(fixed_reports()).await;
        let d = crate::test_dir("api-models-health");
        let store = Store::open(&d).unwrap();
        let base = served(an_api_state(&d, store, &url).await).await;
        let (status, text) = get(&base, "/v1/models").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(fake.asked.take().iter().map(|a| a.1.as_str()).collect::<Vec<_>>(), ["/v1/models", "/admin/reports/health"], "the catalogue and the health report are both read");
        let served: Vec<(String, Value)> = {
            let models: Value = serde_json::from_str(&text).unwrap();
            models["models"].as_array().unwrap().iter().map(|m| (m["id"].as_str().unwrap().to_owned(), m["health"].clone())).collect()
        };
        let route = |route: &str, state: &str, marked_until: Option<i64>| json!({"route": route, "state": state, "marked_until": marked_until});
        let health = |state: &str, routes: Vec<Value>| json!({"state": state, "routes": routes});
        let expected = vec![
            ("zai-a/glm-5.4", health("healthy", vec![route("zai-a/glm-5.4", "healthy", None)])),
            ("zai-a/glm-5.3-flash", health("marked", vec![route("zai-a/glm-5.3-flash", "probing", Some(MARKED_UNTIL))])),
            ("zai-a/mini", health("healthy", vec![route("zai-a/mini", "healthy", None)])),
            ("zai-b/glm-5.4", health("marked", vec![route("zai-b/glm-5.4", "marked", Some(MARKED_UNTIL))])),
            ("glm-5.4", health("degraded", vec![route("zai-a/glm-5.4", "healthy", None), route("zai-b/glm-5.4", "marked", Some(MARKED_UNTIL))])),
            ("glm-5.3-flash", health("marked", vec![route("zai-a/glm-5.3-flash", "probing", Some(MARKED_UNTIL))])),
            ("only-probing", health("marked", vec![route("zai-c/only-probing", "probing", Some(MARKED_UNTIL))])),
            ("mini", health("degraded", vec![route("zai-a/mini", "healthy", None), route("zai-c/mini", "probing", Some(MARKED_UNTIL))])),
        ];
        assert_eq!(
            served.iter().map(|(id, h)| (id.as_str(), h.clone())).collect::<Vec<_>>(),
            expected.iter().map(|(id, h)| (*id, h.clone())).collect::<Vec<_>>(),
            "a provider-qualified entry carries its route's state; a bare entry carries every declaring source's route in configuration order; healthy when every route is, marked when none is, degraded otherwise"
        );
        assert!(
            text.contains(r#"{"id":"zai-a/glm-5.4","vision":true,"health":{"state":"healthy","routes":[{"route":"zai-a/glm-5.4","state":"healthy","marked_until":null}]}}"#),
            "the rest of the entry is as before, and health follows it: {text}"
        );
        let with_health: Vec<Value> = serde_json::from_str::<Value>(&text).unwrap()["models"].as_array().unwrap().clone();
        let failing = Some((StatusCode::INTERNAL_SERVER_ERROR, json!({"error": {"message": "health report failed", "type": "gateway_error"}})));
        for (why, health_route) in [("the gateway answers 5xx", failing), ("the gateway has no such report", None)] {
            let mut answers = fixed_reports();
            answers.remove("/admin/reports/health");
            answers.extend(health_route.map(|answer| ("/admin/reports/health".to_owned(), answer)));
            *fake.answers.lock().unwrap() = answers;
            let (status, answered) = get(&base, "/v1/models").await;
            assert_eq!(status, StatusCode::OK, "the list is still answered when {why}");
            let models: Vec<Value> = serde_json::from_str::<Value>(&answered).unwrap()["models"].as_array().unwrap().clone();
            assert!(models.iter().all(|m| m.get("health").is_none()), "no entry carries the key when {why}: {answered}");
            assert_eq!(
                models,
                with_health.iter().map(|m| {
                    let mut m = m.clone();
                    m.as_object_mut().unwrap().remove("health");
                    m
                }).collect::<Vec<_>>(),
                "the rest of each entry is exactly as before"
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }
