    use super::*;

    async fn served(state: Arc<ApiState>) -> String {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        base
    }

    #[tokio::test]
    async fn the_status_names_the_process_memory_and_the_event_log_length() {
        let d = crate::test_dir("api-memory");
        let store = Store::open(&d.join("home")).unwrap();
        let state = a_quiet_api_state(&d, store.clone()).await;
        let base = served(state.clone()).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        for i in 0..3 {
            state.events.push("261222-0MTr", "task", json!({"i": i}));
        }
        let status = http.get(format!("{base}/v1/status")).send().await.unwrap().json::<Value>().await.unwrap();
        let memory = &status["memory"];
        assert!(memory["rss_bytes"].as_u64().is_some_and(|b| b >= 1024 * 1024), "the kernel's figure for this process: {memory}");
        assert_eq!(memory["event_log"]["len"], json!(3));
        assert_eq!(memory["event_log"]["first_id"], json!(1));
        assert_eq!(memory["event_log"]["cap"], json!(crate::events::MAX_EVENTS));
        assert!(memory["uptime_s"].as_u64().is_some_and(|s| s < 60), "a status read soon after start reports a small age: {memory}");
        #[cfg(target_os = "macos")]
        assert!(memory["footprint_bytes"].as_u64().is_some_and(|b| b > 0), "the footprint is named on macOS: {memory}");

        let page = http.get(format!("{base}/v1/events?since=0")).send().await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(page["first"], json!(1), "nothing was dropped yet");
        assert_eq!(page["next"], json!(3));
        assert_eq!(page["events"].as_array().unwrap().len(), 3);

        for i in 0..(crate::events::MAX_EVENTS + 5) {
            state.events.push("261222-0MTr", "task", json!({"i": i}));
        }
        let status = http.get(format!("{base}/v1/status")).send().await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(status["memory"]["event_log"]["len"], json!(crate::events::MAX_EVENTS), "the log stays at its cap");
        let page = http.get(format!("{base}/v1/events?since=0")).send().await.unwrap().json::<Value>().await.unwrap();
        let events = page["events"].as_array().unwrap();
        assert_eq!(page["first"], json!(9), "eight events were dropped; the page says so");
        assert_eq!(events.len(), crate::events::MAX_EVENTS);
        assert_eq!(events[0]["id"], json!(9), "a reader from the start gets what is kept");
        let tail = http.get(format!("{base}/v1/events?since=8")).send().await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(tail["events"].as_array().unwrap().len(), crate::events::MAX_EVENTS, "a reader at the oldest held id loses nothing");
    }
