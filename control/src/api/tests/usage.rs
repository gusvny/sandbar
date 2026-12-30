use super::*;

type Ask = (String, Option<String>);

#[derive(Clone)]
struct FakeGateway {
    asked: Arc<std::sync::Mutex<Vec<Ask>>>,
    rows: BTreeMap<String, Value>,
    status: StatusCode,
}

async fn gw_answer(State(st): State<FakeGateway>, req: Request) -> Response {
    st.asked.lock().unwrap().push((req.uri().path().to_owned(), req.uri().query().map(str::to_owned)));
    if st.status != StatusCode::OK {
        return (st.status, Json(json!({"error": {"message": "not the gateway's route", "type": "gateway_error"}}))).into_response();
    }
    let task = req.uri().query().and_then(|q| q.strip_prefix("task=")).unwrap_or_default().to_owned();
    Json(st.rows.get(&task).cloned().unwrap_or_else(|| json!([]))).into_response()
}

async fn a_gateway(rows: BTreeMap<String, Value>, status: StatusCode) -> (FakeGateway, String) {
    let fake = FakeGateway { asked: Default::default(), rows, status };
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(gw_answer).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    (fake, url)
}

fn text(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn started_at(store: &Store, id: i64, secs: i64) {
    rusqlite::Connection::open(&store.path).unwrap().execute("UPDATE activity SET started_at = ?1 WHERE id = ?2", rusqlite::params![text(secs), id]).unwrap();
}

fn a_task_with_two_rounds(d: &Path, id: &str, t0: i64) -> Store {
    let store = Store::open(d).unwrap();
    store.insert_task(&task_row(id)).unwrap();
    let agent = store.start_activity(id, "agent", Some(1)).unwrap();
    store.finish_activity(agent, 300.0, "done", None, None).unwrap();
    store.start_activity(id, "verify:control-tests:app", Some(1)).unwrap();
    let review = store.start_activity(id, "review", Some(1)).unwrap();
    store.finish_activity(review, 300.0, "done", None, None).unwrap();
    let running = store.start_activity(id, "agent", Some(2)).unwrap();
    for (row, at) in [(agent, t0), (review, t0 + 600), (running, t0 + 1200)] {
        started_at(&store, row, at);
    }
    store
}

const TASK: &str = "261222-usAg";

#[tokio::test]
async fn a_task_s_usage_comes_from_the_gateway_s_rows_in_round_windows_with_the_cap_flagged() {
    let now = chrono::Utc::now().timestamp();
    let t0 = now - 3600;
    let rows = BTreeMap::from([(
        TASK.to_owned(),
        json!([
            {"created_at": t0 - 10, "model": "glm-5.4", "provider": "zai-a", "prompt_tokens": 1000, "cache_read_tokens": 1000, "completion_tokens": 1},
            {"created_at": t0 + 5, "model": "glm-5.4", "provider": "zai-a", "prompt_tokens": 100, "cache_read_tokens": 90, "completion_tokens": 7},
            {"created_at": t0 + 605, "model": "glm-5.3-flash", "provider": "zai-a", "prompt_tokens": 300, "cache_read_tokens": 0, "completion_tokens": 3},
            {"created_at": t0 + 1205, "model": "glm-5.4", "provider": "zai-b", "prompt_tokens": 25_000_000, "cache_read_tokens": 24_000_000, "completion_tokens": 5},
            {"created_at": t0 + 1215, "model": "glm-5.4", "provider": "zai-b", "prompt_tokens": 174_000, "cache_read_tokens": 174_000, "completion_tokens": 9},
        ]),
    )]);
    let (fake, url) = a_gateway(rows, StatusCode::OK).await;
    let d = crate::test_dir("api-usage-rounds");
    let store = a_task_with_two_rounds(&d, TASK, t0);
    let base = served(an_api_state(&d, store, &url).await).await;
    let (status, body) = get(&base, &format!("/v1/tasks/{TASK}/usage")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    let bucket = |step: &str, round: i64, calls: i64, prompt: i64, cached: i64, completion: i64, max_prompt: i64, started: i64, ended: i64, running: bool, over_cap: bool, models: Value| {
        json!({"step": step, "round": round, "models": models, "calls": calls, "prompt": prompt, "cached": cached, "uncached": prompt - cached, "completion": completion, "max_prompt": max_prompt, "started_at": text(started), "ended_at": text(ended), "running": running, "over_cap": over_cap})
    };
    assert_eq!(
        v["buckets"],
        json!([
            bucket("agent", 1, 1, 100, 90, 7, 100, t0, t0 + 600, false, false, json!(["zai-a/glm-5.4"])),
            bucket("review", 1, 1, 300, 0, 3, 300, t0 + 600, t0 + 1200, false, false, json!(["zai-a/glm-5.3-flash"])),
            bucket("agent", 2, 2, 25_174_000, 24_174_000, 14, 25_000_000, t0 + 1200, v["now"].as_str().and_then(|n| chrono::DateTime::parse_from_rfc3339(n).ok()).map(|n| n.timestamp()).unwrap(), true, true, json!(["zai-b/glm-5.4"])),
            {"step": "other", "round": null, "models": ["zai-a/glm-5.4"], "calls": 1, "prompt": 1000, "cached": 1000, "uncached": 0, "completion": 1, "max_prompt": 1000, "started_at": null, "ended_at": null, "running": false, "over_cap": false}
        ]),
        "one bucket per agent and review round by its window, the running round to now with its figures so far and the cap flagged, the row before the first round kept in other: {v:#?}"
    );
    let now_read = chrono::DateTime::parse_from_rfc3339(v["now"].as_str().unwrap()).unwrap().timestamp();
    let after = chrono::Utc::now().timestamp();
    assert!((t0 + 1800..=after).contains(&now_read), "the last window ends at the control plane's now, read when the answer was built: {} (the test's clock ran {now}..={after})", v["now"]);
    assert_eq!(v["task"], TASK);
    assert_eq!(v["cap"], 20_000_000, "the soft cap travels with the answer");
    assert_eq!(v["total"], json!({"calls": 5, "prompt": 25_175_400, "cached": 24_175_090, "uncached": 1000310, "completion": 25, "max_prompt": 25_000_000}), "the task total sums every bucket, other included: {v:#?}");
    assert_eq!(*fake.asked.lock().unwrap(), vec![("/admin/usage/rows".to_owned(), Some(format!("task={TASK}")))], "the gateway is asked once, for this task's rows only");

    let (status, body) = get(&base, "/v1/tasks/261222-none/usage").await;
    assert_eq!((status, body.as_str()), (StatusCode::NOT_FOUND, r#"{"error":"task-not-found","message":"task \"261222-none\" does not exist"}"#), "an unknown task is refused by name, before the gateway is asked");
    assert_eq!(fake.asked.lock().unwrap().len(), 1, "and the gateway is not asked for it");
}

#[tokio::test]
async fn a_gateway_that_cannot_answer_the_rows_is_a_named_bad_gateway_and_a_task_without_rows_answers_its_rounds() {
    for (status, note) in [(StatusCode::NOT_FOUND, "a gateway too old for the route"), (StatusCode::INTERNAL_SERVER_ERROR, "a gateway in trouble")] {
        let (fake, url) = a_gateway(BTreeMap::new(), status).await;
        let d = crate::test_dir("api-usage-unreachable");
        let store = a_task_with_two_rounds(&d, TASK, chrono::Utc::now().timestamp() - 3600);
        let base = served(an_api_state(&d, store, &url).await).await;
        let (got, body) = get(&base, &format!("/v1/tasks/{TASK}/usage")).await;
        assert_eq!(got, StatusCode::BAD_GATEWAY, "{note}: {body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["error"], "gateway usage unreachable", "{note}: {body}");
        assert!(v["message"].as_str().unwrap().starts_with(&format!("gateway GET /admin/usage/rows?task={TASK} answered {}", status.as_u16())), "{note}: {body}");
        assert_eq!(fake.asked.lock().unwrap().len(), 1);
    }

    let (fake, url) = a_gateway(BTreeMap::new(), StatusCode::OK).await;
    let d = crate::test_dir("api-usage-empty");
    let t0 = chrono::Utc::now().timestamp() - 3600;
    let store = a_task_with_two_rounds(&d, TASK, t0);
    let base = served(an_api_state(&d, store, &url).await).await;
    let (status, body) = get(&base, &format!("/v1/tasks/{TASK}/usage")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    let buckets = v["buckets"].as_array().unwrap();
    assert_eq!(buckets.iter().map(|b| (b["step"].as_str().unwrap(), b["round"].as_i64().unwrap(), b["calls"].as_i64().unwrap(), b["running"].as_bool().unwrap())).collect::<Vec<_>>(), vec![("agent", 1, 0, false), ("review", 1, 0, false), ("agent", 2, 0, true)], "a task whose rounds made no call yet still answers one bucket per round, and no other bucket: {v:#?}");
    assert_eq!(v["total"], json!({"calls": 0, "prompt": 0, "cached": 0, "uncached": 0, "completion": 0, "max_prompt": null}));
    assert_eq!(*fake.asked.lock().unwrap(), vec![("/admin/usage/rows".to_owned(), Some(format!("task={TASK}")))], "the gateway's empty array is the answer's shape, not a refusal");
}
