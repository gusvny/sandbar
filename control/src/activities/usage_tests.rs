use super::usage::{RoundUsageIn, merge_usage};
use super::*;
use crate::store::{SessionRow, TaskRow};
use axum::extract::{Path as AxumPath, RawQuery, State as AxumState};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use sandbar_agent::transcript::{SessionMessageRow, task_round_transcript_path};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc as StdArc, Mutex as StdMutex};

#[derive(Clone, Default)]
struct Fake {
    issued: StdArc<StdMutex<Vec<Value>>>,
    usages: StdArc<StdMutex<BTreeMap<String, Value>>>,
    default_usage: StdArc<StdMutex<Option<Value>>>,
    silent: StdArc<StdMutex<BTreeSet<String>>>,
    stream_usage: StdArc<StdMutex<Option<(u64, u64, u64)>>>,
    rows: StdArc<StdMutex<BTreeMap<String, Value>>>,
    rows_silent: StdArc<StdMutex<BTreeSet<String>>>,
    answered: StdArc<AtomicU64>,
    ttl_s: StdArc<StdMutex<Option<i64>>>,
    revoked: StdArc<StdMutex<BTreeSet<String>>>,
    tokens: StdArc<StdMutex<Vec<(String, String, i64)>>>,
}

async fn issue(AxumState(st): AxumState<Fake>, Json(body): Json<Value>) -> Json<Value> {
    let n = st.answered.fetch_add(1, Ordering::SeqCst) + 1;
    st.issued.lock().unwrap().push(body.clone());
    let id = format!("tok-{n}");
    let expires_at = st.ttl_s.lock().unwrap().map(|ttl| chrono::Utc::now().timestamp() + ttl).unwrap_or(4_000_000_000);
    st.tokens.lock().unwrap().push((id.clone(), body["task_id"].as_str().unwrap_or("").to_owned(), expires_at));
    Json(json!({"id": id, "token": format!("sbt-{n}"), "task_id": body["task_id"], "project": body["project"], "expires_at": expires_at}))
}

async fn list(AxumState(st): AxumState<Fake>) -> Json<Value> {
    let now = chrono::Utc::now().timestamp();
    let revoked = st.revoked.lock().unwrap().clone();
    let tokens: Vec<Value> = st.tokens.lock().unwrap().iter().filter(|(id, _, _)| !revoked.contains(id)).map(|(id, task_id, expires_at)| json!({"id": id, "task_id": task_id, "project": "demo", "expires_at": expires_at, "state": if *expires_at > now { "live" } else { "expired" }})).collect();
    Json(json!({"tokens": tokens}))
}

async fn usage(AxumState(st): AxumState<Fake>, AxumPath(id): AxumPath<String>) -> Response {
    if st.silent.lock().unwrap().contains(&id) {
        return (StatusCode::INTERNAL_SERVER_ERROR, "usage failed: the store is locked").into_response();
    }
    let usages = st.usages.lock().unwrap();
    Json(usages.get(&id).cloned().or_else(|| st.default_usage.lock().unwrap().clone()).unwrap_or_else(|| json!({"requests": 0, "requests_without_usage": 0}))).into_response()
}

async fn revoke() -> &'static str {
    "revoked"
}

async fn usage_rows(AxumState(st): AxumState<Fake>, RawQuery(query): RawQuery) -> Response {
    let task = query.as_deref().and_then(|q| q.strip_prefix("task=")).unwrap_or_default().to_owned();
    if st.rows_silent.lock().unwrap().contains(&task) {
        return (StatusCode::INTERNAL_SERVER_ERROR, "usage rows failed: the store is locked").into_response();
    }
    Json(st.rows.lock().unwrap().get(&task).cloned().unwrap_or_else(|| json!([]))).into_response()
}

async fn models(AxumState(st): AxumState<Fake>, headers: HeaderMap) -> Response {
    let bearer = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    let issued = st.answered.load(Ordering::SeqCst);
    if !(1..=issued).any(|n| bearer == format!("sbt-{n}")) {
        return (StatusCode::UNAUTHORIZED, "missing bearer token").into_response();
    }
    Json(json!({"object": "list", "data": [{"id": "glm-5.4", "object": "model", "owned_by": "zai-coding-cn"}]})).into_response()
}

async fn chat(AxumState(st): AxumState<Fake>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let bearer = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default();
    if !bearer.starts_with("Bearer sbt-") {
        return (StatusCode::UNAUTHORIZED, "bad token").into_response();
    }
    if body.get("stream").and_then(Value::as_bool) != Some(true) {
        return if body.get("tools").is_some() {
            Json(json!({"choices": [{"index": 0, "message": {"role": "assistant", "content": null, "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "ping", "arguments": "{}"}}]}, "finish_reason": "tool_calls"}]})).into_response()
        } else {
            Json(json!({"choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}]})).into_response()
        };
    }
    let frame = json!({"id": "chat-1", "choices": [{"index": 0, "delta": {"content": "the suite is green"}, "finish_reason": "stop"}]});
    let mut answer = format!("data: {frame}\n\n");
    if let Some((prompt, completion, cached)) = *st.stream_usage.lock().unwrap() {
        let usage = json!({"id": "chat-1", "choices": [], "usage": {"prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion, "prompt_tokens_details": {"cached_tokens": cached}}});
        answer.push_str(&format!("data: {usage}\n\n"));
    }
    answer.push_str("data: [DONE]\n\n");
    ([(header::CONTENT_TYPE, "text/event-stream")], answer).into_response()
}

async fn a_gateway() -> (crate::gateway::Gateway, Fake) {
    let st = Fake::default();
    let app = Router::new()
        .route("/admin/tokens", post(issue).get(list))
        .route("/admin/tokens/{id}/usage", get(usage))
        .route("/admin/tokens/{id}", axum::routing::delete(revoke))
        .route("/admin/usage/rows", get(usage_rows))
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    (crate::gateway::Gateway::with_proxy(&format!("http://{addr}"), &format!("http://{addr}")), st)
}

fn a_task(id: &str, owner: Option<&str>) -> TaskRow {
    TaskRow {
        id: id.into(), project: "demo".into(), created_by: "host".into(), owner: owner.map(str::to_owned), created_at: crate::store::now(),
        tags: json!([]), title: "the task".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
        workflow: "quickdev".into(), workflow_id: None, worktrees: json!([]), rounds: 1, close_state: None, modified_at: crate::store::now(),
        interrupts: 0, bases: json!({}),
    }
}

fn a_session(id: &str, kind: &str, bot: Option<&str>) -> SessionRow {
    SessionRow {
        id: id.into(), project: "demo".into(), role: if kind == "bot" { "nightwatch" } else { "assistant" }.into(), title: id.into(),
        model: "glm-5.4".into(), thinking: "medium".into(), permission: "read-only".into(), history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        created_at: crate::store::now(), ended_at: None, agent_session: None, gateway_token_id: None, kind: kind.into(), path: None,
        bot_name: bot.map(str::to_owned), bot_goal: None, api_token_hash: None,
    }
}

async fn a_fixture(tag: &str) -> (PathBuf, Ctx, Fake) {
    let d = crate::test_dir(tag);
    let _ = std::fs::remove_dir_all(&d);
    let ws = d.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&d.join("home")).unwrap();
    store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
    let (gateway, fake) = a_gateway().await;
    (ws, Ctx { store, events: EventLog::new(), gateway, gateway_proxy: String::new(), data_dir: d.join("home") }, fake)
}

async fn a_turn(c: &Ctx, session: &SessionRow) -> (crate::sessions::TurnOutcome, Vec<SessionMessageRow>) {
    let role = crate::sessions::RoleSpec { id: session.role.clone(), prompt: Some("You are a test role.".into()), model: Some(session.model.clone()), thinking: Some("medium".into()), permission: Some("read-only".into()), ..Default::default() };
    let ws = c.store.project("demo").unwrap().unwrap().workspace;
    let input = crate::api::round_input(session, &role, "how is the suite?".into(), None, "No uncommitted changes in app.".into(), "read-only".into(), &ws);
    let turns = crate::sessions::RunningTurns::default();
    let _claimed = turns.claim(&session.id, "demo").await.unwrap();
    let outcome = crate::sessions::run_turn(&c.store, &c.gateway, &turns, &crate::agent_runtime::SessionInfo::from(session), &c.data_dir, &input, Vec::new(), |_| {}).await;
    turns.release(&session.id).await;
    let fresh = c.store.session(&session.id).unwrap().unwrap();
    let rows = crate::sessions::session_messages_read(&c.store, &fresh).await.unwrap();
    (outcome, rows)
}

async fn a_round_transcript(c: &Ctx, task: &str, kind: &str, round: i64, at_ms: i64, calls: &[(i64, i64, i64, i64)]) -> PathBuf {
    let path = task_round_transcript_path(&c.data_dir, task, kind, round);
    sandbar_agent::transcript::create_transcript(&path, &format!("{task}-{kind}-{round}"), &c.data_dir).await.unwrap();
    let mut text = std::fs::read_to_string(&path).unwrap();
    let mut parent = Value::Null;
    for (nth, (input, output, cache_read, _)) in calls.iter().enumerate() {
        let at = at_ms + nth as i64;
        let mut reply = rpi_ai::types::AssistantMessage::empty(rpi_ai::types::Api::OpenaiCompletions, "sandbar-gateway", "glm-5.4", at);
        reply.content = vec![rpi_ai::types::Content::text("done")];
        reply.usage = rpi_ai::types::Usage { input: *input, output: *output, cache_read: *cache_read, ..rpi_ai::types::Usage::zero() };
        let line = serde_json::to_string(&json!({
            "kind": "entry", "lane": "main", "type": "message", "id": format!("a{at}"), "seq": at, "parentId": parent, "timestamp": at,
            "message": serde_json::to_value(rpi_agent::AgentMessage::Assistant(Box::new(reply))).unwrap(),
        }))
        .unwrap();
        text.push_str(&line);
        text.push('\n');
        parent = json!(format!("a{at}"));
    }
    std::fs::write(&path, text).unwrap();
    path
}

const THE_SAME_FIGURES: (i64, i64, i64, i64) = (4000, 3000, 8000, 0);

async fn a_round(c: &Ctx, fake: &Fake, task: &str, round: i64, model: &str, gateway_usage: Option<Value>, calls: &[(i64, i64, i64, i64)]) -> Value {
    let at = 1_700_000_000_000i64 + round * 10_000;
    let transcript = a_round_transcript(c, task, "agent", round, at, calls).await;
    let issued = c.gateway.issue(task, "demo", 60).await.unwrap();
    match &gateway_usage {
        Some(usage) => {
            fake.usages.lock().unwrap().insert(issued.id.clone(), usage.clone());
        }
        None => {
            fake.silent.lock().unwrap().insert(issued.id.clone());
        }
    }
    let act = c.store.start_activity(task, "agent", Some(round)).unwrap();
    let tokens = Acts::round_tokens(c, RoundUsageIn { task, role: crate::roles::TASK_ROLE, round, token_ids: std::slice::from_ref(&issued.id), transcript: &transcript, since_ms: at }).await;
    c.store.finish_activity(act, 1.0, "done", Some(&tokens), Some(calls.len() as i64)).unwrap();
    c.store.set_activity_result(act, &json!({"status": "done", "model": model, "declared_model": "glm-5.4", "model_route": model})).unwrap();
    tokens
}

async fn task_view_over(c: &Ctx, task: &str) -> Value {
    let no_temporal = temporalio_client::callback_based::CallbackBasedGrpcService {
        callback: StdArc::new(|_req| {
            Box::pin(async {
                Err(temporalio_client::tonic::Status::unimplemented(
                    "Method temporal.api.workflowservice.v1.WorkflowService/GetSystemInfo is unimplemented",
                ))
            })
        }),
    };
    let connection = temporalio_client::Connection::connect(
        temporalio_client::ConnectionOptions::new(url::Url::parse("http://127.0.0.1:1").unwrap())
            .service_override(no_temporal)
            .dns_load_balancing(None)
            .build(),
    )
    .await
    .unwrap();
    let state = StdArc::new(crate::api::ApiState {
        store: c.store.reopen().unwrap(),
        events: EventLog::new(),
        temporal: temporalio_client::Client::new(connection, temporalio_client::ClientOptions::new("default").build()).unwrap(),
        gateway_ok: Default::default(),
        version: crate::version(),
        build: "test",
        gateway_proxy: String::new(),
        decided: Default::default(),
        running: Default::default(),
        gateway: c.gateway.clone(),
        data_dir: c.data_dir.clone(),
        work_cache: Default::default(),
        guide: sandbar_agent::guide::Guide::at(c.data_dir.join("no-guide")),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, crate::api::router(state)).await.unwrap(); });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let answered = http.get(format!("{base}/v1/tasks/{task}")).send().await.unwrap();
    assert_eq!(answered.status(), reqwest::StatusCode::OK);
    answered.json().await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_of_a_bots_task_and_of_a_bots_session_names_the_bot_and_a_persons_does_not() {
    let (ws, c, fake) = a_fixture("usage-token-bot").await;
    c.store.insert_task(&a_task("261214-b0tA", Some("nightwatch"))).unwrap();
    c.store.insert_task(&a_task("261214-n0b0", None)).unwrap();
    let bot_session = a_session("261214-b0tS", "bot", Some("nightwatch"));
    let person = a_session("261214-p0rS", "chat", None);
    c.store.insert_session(&bot_session).unwrap();
    c.store.insert_session(&person).unwrap();

    Acts::issue_round_token(&c, "261214-b0tA", "demo").await.unwrap();
    Acts::issue_round_token(&c, "261214-b0tA", "demo").await.unwrap();
    Acts::issue_round_token(&c, "261214-n0b0", "demo").await.unwrap();
    assert_eq!(a_turn(&c, &bot_session).await.0.status, "done");
    assert_eq!(a_turn(&c, &person).await.0.status, "done");
    for line in crate::cli::check::check(&c.gateway, "glm-5.4").await {
        assert!(line.ok, "{}", line.text());
    }
    assert_eq!(c.gateway.catalog().await.unwrap().iter().map(|m| m.id.clone()).collect::<Vec<_>>(), ["glm-5.4"]);

    let issued = fake.issued.lock().unwrap().clone();
    assert_eq!(issued.len(), 7, "two rounds of the bot's task, a turn each, the check's token and the catalogue's: {issued:?}");
    let body_of = |task: &str| issued.iter().filter(|body| body["task_id"] == json!(task)).cloned().collect::<Vec<_>>();
    let bots = body_of("261214-b0tA");
    assert_eq!(bots.len(), 2, "the agent round and the review round of the bot's task: {bots:?}");
    assert!(bots.iter().all(|body| body["bot"] == json!("nightwatch")), "both name the task's owner: {bots:?}");
    let ownerless = body_of("261214-n0b0");
    assert_eq!(ownerless.len(), 1);
    assert!(ownerless[0].get("bot").is_none(), "a task nobody owns sends none: {ownerless:?}");
    let bot_turn = body_of("session:261214-b0tS");
    assert_eq!(bot_turn.len(), 1);
    assert_eq!(bot_turn[0]["bot"], json!("nightwatch"), "a turn of a session that is a bot's names the bot as the session records it: {bot_turn:?}");
    let persons = body_of("session:261214-p0rS");
    assert_eq!(persons.len(), 1);
    assert!(persons[0].get("bot").is_none(), "a person's session sends none: {persons:?}");
    for (none, count) in [("check", 1), ("models:catalog", 1)] {
        let bodies = body_of(none);
        assert_eq!(bodies.len(), count, "{none}: {bodies:?}");
        assert!(bodies.iter().all(|body| body.get("bot").is_none()), "the {none} token names no bot: {bodies:?}");
    }
    assert!(issued.iter().all(|body| body.get("owner").is_none()), "no data directory was named, so no owner is sent: {issued:?}");
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rounds_record_names_the_sources_that_ran_it_and_each_move() {
    let (ws, c, fake) = a_fixture("usage-round-record").await;
    let task = "261214-rNd1";
    c.store.insert_task(&a_task(task, None)).unwrap();
    let classes = json!({"succeeded": 10, "quota": 0, "authentication": 0, "bad request": 0, "server error": 0, "timed out": 0, "transport": 0});
    let first = a_round(&c, &fake, task, 1, "glm-5.4", Some(json!({
        "prompt_tokens": 12000, "completion_tokens": 3000, "cache_read_tokens": 8000, "cache_write_tokens": null, "total_tokens": 15000, "requests": 10,
        "sources": [{"route": "zai-a/glm-5.4", "calls": 10}], "classes": classes, "moved_from": []
    })), &[THE_SAME_FIGURES]).await;
    let second = a_round(&c, &fake, task, 2, "glm-5.4", Some(json!({
        "prompt_tokens": 12000, "completion_tokens": 3000, "cache_read_tokens": 8000, "cache_write_tokens": null, "total_tokens": 15000, "requests": 10,
        "sources": [{"route": "zai-b/glm-5.4", "calls": 10}],
        "classes": {"succeeded": 9, "quota": 1, "authentication": 0, "bad request": 0, "server error": 0, "timed out": 0, "transport": 0},
        "moved_from": [{"from": "zai-a/glm-5.4", "why": "quota", "moves": 2}]
    })), &[THE_SAME_FIGURES]).await;
    let third = a_round(&c, &fake, task, 3, "glm-5.4", None, &[THE_SAME_FIGURES]).await;

    assert_eq!((first["sources"].clone(), first["moved_from"].clone(), first["classes"].clone()), (json!(["zai-a/glm-5.4"]), json!([]), classes), "the activity's tokens hold the sources, the moves and the classes: {first}");
    assert_eq!((first["input"].clone(), first["output"].clone(), first["cached"].clone(), first["usage_source"].clone()), (json!(12000), json!(3000), json!(8000), json!("gateway")), "the totals are the gateway's rows: {first}");
    assert_eq!((second["sources"].clone(), second["moved_from"].clone()), (json!(["zai-b/glm-5.4"]), json!([{"from": "zai-a/glm-5.4", "why": "quota"}])), "{second}");
    assert_eq!(second["classes"]["quota"], 1);
    assert_eq!((third["sources"].clone(), third["moved_from"].clone(), third["usage_source"].clone()), (json!([]), json!([]), json!("none")), "a round the gateway answered nothing for shows empty sources and no move: {third}");

    let acts = c.store.activities_of(task).unwrap();
    assert_eq!(acts.iter().map(|a| a.tokens.as_ref().map(|t| t["sources"].clone())).collect::<Vec<_>>(), [Some(json!(["zai-a/glm-5.4"])), Some(json!(["zai-b/glm-5.4"])), Some(json!([]))], "each row keeps its own");

    let view = task_view_over(&c, task).await;
    assert_eq!(
        view[crate::api::MODEL_CHAIN_KEY]["rounds"],
        json!([
            {"round": 1, "role": "developer", "model": "glm-5.4", "sources": ["zai-a/glm-5.4"], "moved_from": []},
            {"round": 2, "role": "developer", "model": "glm-5.4", "sources": ["zai-b/glm-5.4"], "moved_from": [{"from": "zai-a/glm-5.4", "why": "quota"}]},
            {"round": 3, "role": "developer", "model": "glm-5.4", "sources": [], "moved_from": []}
        ]),
        "GET /v1/tasks/{{id}} answers model_chain.rounds beside the chain: {}",
        view[crate::api::MODEL_CHAIN_KEY]
    );
    assert_eq!((view[crate::api::MODEL_CHAIN_KEY]["used"].clone(), view[crate::api::MODEL_CHAIN_KEY]["declared"].clone()), (json!("glm-5.4"), json!("glm-5.4")));

    let lines = crate::cli::task::model_lines(&view);
    assert_eq!(
        lines,
        vec![
            "  model glm-5.4  declared glm-5.4".to_owned(),
            "  round 1: glm-5.4 on zai-a/glm-5.4".to_owned(),
            "  round 2: glm-5.4 on zai-b/glm-5.4".to_owned(),
            "  moved from zai-a/glm-5.4 (quota)".to_owned(),
            "  round 3: glm-5.4  (no source on record)".to_owned(),
        ],
        "task show prints one line per round under the model chain, and a move under its round"
    );

    let declared = crate::fallback::declared_model(crate::fallback::recorded_declared_model(&acts), &json!({}), None);
    let facts = crate::history::HistoryFacts {
        task_id: task.into(),
        project: "demo".into(),
        close_state: "completed".into(),
        activities: acts.iter().map(|a| (a.kind.clone(), a.status.clone().unwrap_or_default(), a.elapsed_s, a.tokens.clone(), a.round)).collect(),
        model: crate::fallback::model_used(&acts),
        model_rounds: crate::fallback::round_sources(&acts, &declared),
        ..Default::default()
    };
    let md = crate::history::render(&facts);
    let model = md.split("## Model\n\n").nth(1).unwrap().split("## Cost").next().unwrap();
    assert_eq!(
        model,
        "- round 1: glm-5.4 on zai-a/glm-5.4\n- round 2: glm-5.4 on zai-b/glm-5.4\n  - moved from zai-a/glm-5.4 (quota)\n- round 3: glm-5.4\n\n",
        "the history file carries the same two lines in that round's section: {md}"
    );
    assert!(md.contains("| agent | done | 1.00 | 12000/3000/8000 |") && md.contains("| agent | done | 1.00 | unknown |"), "the cost table shows the gateway's figures and says unknown for the round without them: {md}");
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_whose_usage_the_gateway_did_not_answer_records_unknown_totals() {
    let (ws, c, fake) = a_fixture("usage-round-unknown").await;
    let task = "261214-rNd2";
    c.store.insert_task(&a_task(task, None)).unwrap();
    let tokens = a_round(&c, &fake, task, 1, "glm-5.4", None, &[THE_SAME_FIGURES]).await;
    let second = a_round(&c, &fake, task, 2, "glm-5.4", Some(json!({"requests": 3, "requests_without_usage": 3, "prompt_tokens": null, "completion_tokens": null, "cache_read_tokens": null, "sources": [{"route": "zai-a/glm-5.4"}], "classes": {"quota": 3}})), &[THE_SAME_FIGURES]).await;
    for tokens in [&tokens, &second] {
        assert_eq!(tokens["usage_source"], "none", "the record says its totals are unknown: {tokens}");
        assert_eq!((tokens["input"].clone(), tokens["output"].clone(), tokens["cached"].clone()), (Value::Null, Value::Null, Value::Null), "never zeros as measured figures: {tokens}");
        assert_eq!(tokens["usage_missing"], crate::gateway::GATEWAY_USAGE_MISSING, "{tokens}");
        assert!(tokens.get("usage_disagreement").is_none(), "nothing can be compared against figures nobody measured: {tokens}");
    }
    assert_eq!(tokens["requests"], Value::Null, "a gateway that did not answer: not even a count is invented: {tokens}");
    assert_eq!((tokens["sources"].clone(), tokens["moved_from"].clone()), (json!([]), json!([])), "{tokens}");
    assert_eq!((second["requests"].clone(), second["sources"].clone(), second["classes"].clone()), (json!(3), json!(["zai-a/glm-5.4"]), json!({"quota": 3})), "a gateway that answered and measured nothing still has its sources and classes kept: {second}");

    let acts = c.store.activities_of(task).unwrap();
    let shown: Vec<Value> = acts.iter().map(|a| serde_json::to_value(a).unwrap()).collect();
    assert_eq!(shown.iter().map(crate::cli::client::tokens_cell).collect::<Vec<_>>(), ["unknown", "unknown"], "task show's token cell says so too");
    let declared = crate::fallback::declared_model(crate::fallback::recorded_declared_model(&acts), &json!({}), None);
    let facts = crate::history::HistoryFacts {
        close_state: "completed".into(),
        activities: acts.iter().map(|a| (a.kind.clone(), a.status.clone().unwrap_or_default(), a.elapsed_s, a.tokens.clone(), a.round)).collect(),
        model_rounds: crate::fallback::round_sources(&acts, &declared),
        ..Default::default()
    };
    let md = crate::history::render(&facts);
    assert!(md.contains("| agent | done | 1.00 | unknown |") && md.contains("tokens input 0, output 0, cached 0."), "the history says unknown and adds nothing: {md}");
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}

#[test]
fn the_usage_of_several_tokens_is_summed_figure_by_figure_and_joined_list_by_list() {
    let merged = merge_usage(&[
        json!({"prompt_tokens": 12000, "completion_tokens": 3000, "cache_read_tokens": 8000, "total_tokens": 15000, "requests": 3, "requests_without_usage": 1,
               "sources": [{"route": "zai-a/glm-5.4", "requests": 3}], "moved_from": [{"from": "zai-a", "why": "http 5xx"}], "classes": {"succeeded": 2, "quota": 1}}),
        json!({"prompt_tokens": 1000, "completion_tokens": 1000, "cache_read_tokens": 0, "total_tokens": 2000, "requests": 1, "requests_without_usage": 0,
               "sources": [{"route": "zai-a/glm-5.4", "requests": 1}, {"route": "deepseek/deepseek-v4", "requests": 0}], "moved_from": [{"from": "zai-a", "why": "http 5xx"}], "classes": {"succeeded": 1}}),
    ]);
    assert_eq!(merged["prompt_tokens"], 13000);
    assert_eq!(merged["completion_tokens"], 4000);
    assert_eq!(merged["cache_read_tokens"], 8000);
    assert_eq!(merged["total_tokens"], 17000);
    assert_eq!((merged["requests"].clone(), merged["requests_without_usage"].clone()), (json!(4), json!(1)));
    assert_eq!(merged["sources"], json!([{"route": "zai-a/glm-5.4", "requests": 3}, {"route": "zai-a/glm-5.4", "requests": 1}, {"route": "deepseek/deepseek-v4", "requests": 0}]));
    assert_eq!(merged["classes"], json!({"succeeded": 3, "quota": 1}), "the figures inside a class are summed too");
    assert_eq!(merged["moved_from"], json!([{"from": "zai-a", "why": "http 5xx"}, {"from": "zai-a", "why": "http 5xx"}]), "lists are joined; the readers that follow deduplicate them");
    assert_eq!(merge_usage(&[json!({"requests": 2}), json!({"requests": 3})])["requests"], 5);
    assert_eq!(merge_usage(&[]), json!({}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_that_renewed_its_gateway_token_records_every_token_and_sums_their_usage() {
    let (ws, c, fake) = a_fixture("usage-round-renewed").await;
    let task = "261222-r3n3";
    c.store.insert_task(&a_task(task, Some("Cod"))).unwrap();
    let at = 1_700_000_000_000i64;
    let transcript = a_round_transcript(&c, task, "agent", 1, at, &[THE_SAME_FIGURES, (1000, 1000, 0, 0)]).await;
    let first = c.gateway.issue_for(task, "demo", 60, Some("Cod")).await.unwrap();
    let second = c.gateway.issue_for(task, "demo", 60, Some("Cod")).await.unwrap();
    {
        let mut usages = fake.usages.lock().unwrap();
        usages.insert(first.id.clone(), json!({"requests": 3, "requests_without_usage": 0, "prompt_tokens": 12000, "completion_tokens": 3000, "cache_read_tokens": 8000, "sources": [{"route": "zai-a/glm-5.4"}], "moved_from": [{"from": "deepseek", "why": "http 5xx"}], "classes": {"succeeded": 3}}));
        usages.insert(second.id.clone(), json!({"requests": 1, "requests_without_usage": 0, "prompt_tokens": 1000, "completion_tokens": 1000, "cache_read_tokens": 0, "sources": [{"route": "zai-a/glm-5.4"}, {"route": "deepseek/deepseek-v4"}], "classes": {"succeeded": 1}}));
    }
    let act = c.store.start_activity(task, "agent", Some(1)).unwrap();
    let token_ids = vec![first.id.clone(), second.id.clone()];
    c.store.set_activity_tokens(act, &Acts::tokens_named(&token_ids), None).unwrap();
    let tokens = Acts::round_tokens(&c, RoundUsageIn { task, role: crate::roles::TASK_ROLE, round: 1, token_ids: &token_ids, transcript: &transcript, since_ms: at }).await;
    c.store.finish_activity(act, 1.0, "done", Some(&tokens), Some(2)).unwrap();
    assert_eq!((tokens["input"].clone(), tokens["output"].clone(), tokens["cached"].clone(), tokens["requests"].clone()), (json!(13000), json!(4000), json!(8000), json!(4)), "the round's figures are the sum over every token it used: {tokens}");
    assert_eq!(tokens["usage_source"], "gateway", "{tokens}");
    assert!(tokens.get("usage_disagreement").is_none(), "the agent's own figures agree with the sum: {tokens}");
    assert_eq!(tokens["sources"], json!(["zai-a/glm-5.4", "deepseek/deepseek-v4"]), "the sources of both tokens, each named once: {tokens}");
    assert_eq!(tokens["moved_from"], json!([{"from": "deepseek", "why": "http 5xx"}]), "{tokens}");
    assert_eq!(tokens["classes"], json!({"succeeded": 4}), "{tokens}");
    assert_eq!((tokens["token_id"].clone(), tokens["token_ids"].clone()), (json!(first.id), json!([first.id.clone(), second.id.clone()])), "the row names the first token and every one that followed");
    assert!(c.store.recorded_gateway_token_ids().unwrap().contains(&second.id), "reconciliation can prove the renewed token is this plane's");
    assert_eq!(Acts::revoke_round_tokens(&c, &token_ids).await, format!("{}: revoked; {}: revoked", first.id, second.id), "every token the round used is revoked once it is over");
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_lease_renews_an_expired_token_for_the_same_task_and_records_it_on_the_rounds_row() {
    let (ws, c, fake) = a_fixture("usage-round-lease").await;
    let task = "261222-r3n3";
    c.store.insert_task(&a_task(task, Some("Cod"))).unwrap();
    *fake.ttl_s.lock().unwrap() = Some(1);
    let issued = c.gateway.issue_for(task, "demo", 1, Some("Cod")).await.unwrap();
    let act = c.store.start_activity(task, "agent", Some(1)).unwrap();
    c.store.set_activity_tokens(act, &Acts::tokens_named(std::slice::from_ref(&issued.id)), None).unwrap();
    let lease = Acts::round_lease(&c, act, "agent", &issued).await;
    assert_eq!(lease.ids(), [issued.id.clone()], "the lease starts on the token the activity issued");
    tokio::time::sleep(std::time::Duration::from_millis(1_200)).await;
    let shown = sandbar_agent::round_token::Bearer::Round(lease.clone()).presented().await;
    assert_eq!(shown, "sbt-2", "the round presents the renewed token");
    assert_eq!(lease.ids(), ["tok-1", "tok-2"], "{:?}", lease.ids());
    let issued_bodies = fake.issued.lock().unwrap().clone();
    assert_eq!(issued_bodies.iter().map(|b| (b["task_id"].as_str(), b["project"].as_str(), b["ttl_s"].as_u64(), b["bot"].as_str())).collect::<Vec<_>>(), [(Some(task), Some("demo"), Some(1), Some("Cod")), (Some(task), Some("demo"), Some(TOKEN_TTL_S), Some("Cod"))], "the renewal is for the same task and bot, with a round's full lifetime");
    let listed = c.gateway.list_tokens().await.unwrap();
    assert_eq!(listed.iter().map(|t| (t.id.as_str(), t.task_id.as_str(), t.state.as_deref())).collect::<Vec<_>>(), [("tok-1", task, Some("expired")), ("tok-2", task, Some("live"))], "the gateway's tokens table shows the renewed token for the task");
    let row = c.store.activity(act).unwrap().unwrap();
    assert_eq!(crate::gateway::Gateway::recorded_token_ids(row.tokens.as_ref().unwrap()), vec!["tok-1", "tok-2"], "the round's row names the renewed token at once: {:?}", row.tokens);
    let events = c.events.after(0);
    assert_eq!(json!(events.iter().filter(|e| e.kind == "token").map(|e| e.change.clone()).collect::<Vec<_>>()), json!([{"kind": "agent", "activity_id": act, "renewed": true, "previous": "tok-1", "current": "tok-2", "token_ids": ["tok-1", "tok-2"]}]), "the event log says the token was renewed");
    fake.revoked.lock().unwrap().insert("tok-2".to_owned());
    tokio::time::sleep(std::time::Duration::from_millis(1_200)).await;
    assert_eq!(sandbar_agent::round_token::Bearer::Round(lease.clone()).presented().await, "sbt-2", "a token the gateway revoked is not renewed: the request presents it, and the gateway's 401 ends the round");
    assert_eq!(lease.ids(), ["tok-1", "tok-2"]);
    assert_eq!(fake.issued.lock().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_disagreement_between_the_agent_and_the_gateway_is_recorded_as_a_defect() {
    let (ws, c, fake) = a_fixture("usage-disagreement").await;
    let task = "261214-rNd3";
    c.store.insert_task(&a_task(task, None)).unwrap();
    let answered = |prompt: i64| {
        Some(json!({
            "prompt_tokens": prompt, "completion_tokens": 3000, "cache_read_tokens": 8000, "requests": 3,
            "sources": [{"route": "zai-b/glm-5.4"}], "moved_from": [], "classes": {"succeeded": 3}
        }))
    };
    let same = a_round(&c, &fake, task, 1, "glm-5.4", answered(12000), &[THE_SAME_FIGURES]).await;
    let apart = a_round(&c, &fake, task, 2, "glm-5.4", answered(12001), &[THE_SAME_FIGURES]).await;
    let unspoken = a_round(&c, &fake, task, 3, "glm-5.4", answered(12000), &[]).await;
    let unmeasured = a_round(&c, &fake, task, 4, "glm-5.4", None, &[THE_SAME_FIGURES]).await;
    assert!(same.get("usage_disagreement").is_none() && unspoken.get("usage_disagreement").is_none() && unmeasured.get("usage_disagreement").is_none(), "equal figures write nothing, and neither does a side nobody knows: {same} {unspoken} {unmeasured}");
    assert_eq!(apart["usage_disagreement"], "usage disagreement: the agent reported 12000 in, 3000 out, 8000 cached; the gateway's rows hold 12001 in, 3000 out, 8000 cached", "the round's record carries the line: {apart}");
    assert_eq!(apart["input"], 12001, "the gateway's rows stay the totals: {apart}");

    let events = c.events.after(0);
    assert_eq!(events.len(), 1, "one event for the whole task, and only for the round that disagrees: {events:?}");
    assert_eq!((events[0].task.as_str(), events[0].kind.as_str()), (task, "usage_disagreement"));
    assert_eq!(
        events[0].change,
        json!({"round": 2, "role": "developer", "agent": {"input": 12000, "output": 3000, "cached": 8000}, "gateway": {"prompt": 12001, "completion": 3000, "cache_read": 8000}}),
        "the event carries both sides"
    );

    let review = a_round_transcript(&c, task, "review", 2, 1_700_000_000_000, &[(1, 1, 1, 0)]).await;
    let issued = c.gateway.issue(task, "demo", 60).await.unwrap();
    fake.usages.lock().unwrap().insert(issued.id.clone(), answered(12000).unwrap());
    let tokens = Acts::round_tokens(&c, RoundUsageIn { task, role: "reviewer", round: 2, token_ids: std::slice::from_ref(&issued.id), transcript: &review, since_ms: 1_700_000_000_000 }).await;
    assert_eq!(tokens["usage_disagreement"], "usage disagreement: the agent reported 2 in, 1 out, 1 cached; the gateway's rows hold 12000 in, 3000 out, 8000 cached", "{tokens}");
    let events = c.events.after(0);
    assert_eq!((events.len(), events[1].change["role"].clone(), events[1].change["round"].clone()), (2, json!("reviewer"), json!(2)), "a review round's disagreement is its own event: {events:?}");
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_never_takes_its_totals_from_the_agents_own_report() {
    let (ws, c, fake) = a_fixture("usage-turn").await;
    let session = a_session("261214-p0rT", "chat", None);
    c.store.insert_session(&session).unwrap();
    *fake.stream_usage.lock().unwrap() = Some((99, 1, 0));
    *fake.default_usage.lock().unwrap() = Some(json!({"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3, "requests": 2}));

    let first = a_turn(&c, &session).await.0;
    assert_eq!(first.status, "done", "{:?}", first.error);
    let token = first.token_id.clone().unwrap();
    assert_eq!((token.as_str(), first.usage.as_ref().map(|u| u["prompt_tokens"].clone())), ("tok-1", Some(json!(11))), "the gateway's figures, though the agent reported 99: {:?}", first.usage);
    fake.silent.lock().unwrap().insert("tok-2".to_owned());
    let outcome = a_turn(&c, &session).await.0;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert!(outcome.usage.is_none(), "with the gateway's usage absent the turn's usage is absent, never the agent's own 99: {:?}", outcome.usage);
    let done = crate::sessions::finish_turn(&c.store, &session.id, &outcome, None, "glm-5.4").unwrap();
    assert_eq!(done["usage"], Value::Null, "the done frame says the same: {done}");
    let meter = outcome.meter.as_ref().expect("the turn still writes its meter");
    assert_eq!((meter.input_tokens, meter.output_tokens, meter.cached_tokens), (None, None, None));
    assert!(meter.line().contains("this turn's tokens were not measured (gateway usage missing)"), "the meter says so: {}", meter.line());

    let row = c.store.session(&session.id).unwrap().unwrap();
    let path = PathBuf::from(row.path.clone().unwrap());
    let entries = sandbar_agent::usage::turn_records(&path).await;
    assert_eq!(entries.len(), 2, "one usage entry per turn: {entries:?}");
    assert_eq!(entries[1]["usage"], Value::Null, "the transcript's record holds no usage: {}", entries[1]);
    assert_eq!(entries[1]["usage_missing"], crate::gateway::GATEWAY_USAGE_MISSING, "the reason is kept: {}", entries[1]);
    assert_eq!((entries[1]["sources"].clone(), entries[1]["moved_from"].clone()), (json!([]), json!([])), "{}", entries[1]);
    assert_eq!(entries[1]["token_id"], "tok-2");
    let assistant = crate::sessions::session_messages_read(&c.store, &row).await.unwrap().into_iter().filter(|m| m.role == "assistant").last().unwrap();
    assert!(assistant.usage.is_none(), "the session message's record carries no figures nobody measured: {:?}", assistant.usage);
    assert_eq!(assistant.meter.as_ref().unwrap()["unmeasured_reason"], crate::gateway::GATEWAY_USAGE_MISSING);

    *fake.stream_usage.lock().unwrap() = Some((11, 7, 3));
    let third = a_turn(&c, &session).await.0;
    assert_eq!(third.status, "done", "{:?}", third.error);
    let usage = third.usage.as_ref().expect("the gateway measured this one");
    assert_eq!((usage["prompt_tokens"].clone(), usage["completion_tokens"].clone(), usage["cache_read_tokens"].clone()), (json!(11), json!(7), json!(3)), "the turn's totals are the gateway's figures: {usage}");
    assert!(!third.meter.as_ref().unwrap().line().contains("not measured"), "a measured turn's meter shows the gateway's figures: {}", third.meter.as_ref().unwrap().line());
    let entries = sandbar_agent::usage::turn_records(&path).await;
    assert_eq!(entries.len(), 3, "one usage entry per turn: {entries:?}");
    assert_eq!(entries[0]["usage_disagreement"], "usage disagreement: the agent reported 99 in, 1 out, 0 cached; the gateway's rows hold 11 in, 7 out, 3 cached", "the first turn's own figures disagreed, and that is on its record: {}", entries[0]);
    assert!(entries[2].get("usage_disagreement").is_none(), "equal figures write nothing: {}", entries[2]);
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_whose_transcript_disagrees_with_the_gateway_carries_the_line_on_the_session_message() {
    let (ws, c, fake) = a_fixture("usage-turn-disagreement").await;
    let session = a_session("261214-p0rU", "chat", None);
    c.store.insert_session(&session).unwrap();
    *fake.stream_usage.lock().unwrap() = Some((99, 1, 0));
    *fake.default_usage.lock().unwrap() = Some(json!({"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3, "requests": 2, "sources": [{"route": "zai-b/glm-5.4"}], "moved_from": [{"from": "zai-a/glm-5.4", "why": "quota", "moves": 1}], "classes": {"succeeded": 2}}));
    let outcome = a_turn(&c, &session).await.0;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    let usage = outcome.usage.as_ref().unwrap();
    assert_eq!((usage["prompt_tokens"].clone(), usage["completion_tokens"].clone(), usage["cache_read_tokens"].clone()), (json!(11), json!(7), json!(3)), "the turn's totals are the gateway's, never the agent's 99: {usage}");
    let line = "usage disagreement: the agent reported 99 in, 1 out, 0 cached; the gateway's rows hold 11 in, 7 out, 3 cached";
    let row = c.store.session(&session.id).unwrap().unwrap();
    let entries = sandbar_agent::usage::turn_records(&PathBuf::from(row.path.clone().unwrap())).await;
    assert_eq!(entries.last().unwrap()["usage_disagreement"], line, "the transcript's record: {entries:?}");
    let assistant = crate::sessions::session_messages_read(&c.store, &row).await.unwrap().into_iter().find(|m| m.role == "assistant").unwrap();
    let recorded = assistant.usage.as_ref().unwrap();
    assert_eq!(recorded["usage_disagreement"], line, "the session message's record carries the same line: {recorded}");
    assert_eq!((recorded["sources"].clone(), recorded["moved_from"].clone(), recorded["classes"].clone()), (json!(["zai-b/glm-5.4"]), json!([{"from": "zai-a/glm-5.4", "why": "quota"}]), json!({"succeeded": 2})), "and the sources that ran it, its moves and its classes: {recorded}");
    assert_eq!((recorded["input"].clone(), recorded["output"].clone(), recorded["cached"].clone()), (json!(11), json!(7), json!(3)), "the gateway's figures, never the agent's 99: {recorded}");
    assert!(c.events.after(0).is_empty(), "a session turn is no task: its disagreement goes on the record alone");
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}

const CAP: i64 = crate::usage::USAGE_ROUND_CAP_TOKENS;

fn started_at(store: &Store, id: i64, secs: i64) {
    let at = chrono::DateTime::from_timestamp(secs, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    rusqlite::Connection::open(&store.path).unwrap().execute("UPDATE activity SET started_at = ?1 WHERE id = ?2", rusqlite::params![at, id]).unwrap();
}

fn a_usage_row(created_at: i64, prompt: i64) -> Value {
    json!({"created_at": created_at, "model": "glm-5.4", "provider": "zai-a", "prompt_tokens": prompt, "cache_read_tokens": prompt / 2, "completion_tokens": 1})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_over_the_cap_is_logged_when_it_closes_with_nobody_reading_its_usage() {
    let (ws, c, fake) = a_fixture("usage-cap-at-close").await;
    let task = "261222-cAp1";
    c.store.insert_task(&a_task(task, None)).unwrap();
    let now = chrono::Utc::now().timestamp();
    let first_attempt = c.store.start_activity(task, "agent", Some(1)).unwrap();
    c.store.finish_activity(first_attempt, 1.0, "done", None, None).unwrap();
    let second_attempt = c.store.start_activity(task, "agent", Some(1)).unwrap();
    c.store.finish_activity(second_attempt, 1.0, "done", None, None).unwrap();
    let review = c.store.start_activity(task, "review", Some(1)).unwrap();
    c.store.finish_activity(review, 1.0, "done", None, None).unwrap();
    let running = c.store.start_activity(task, "agent", Some(2)).unwrap();
    for (row, at) in [(first_attempt, now - 3600), (second_attempt, now - 2400), (review, now - 1200), (running, now - 600)] {
        started_at(&c.store, row, at);
    }
    fake.rows.lock().unwrap().insert(
        task.to_owned(),
        json!([
            a_usage_row(now - 3700, CAP * 2),
            a_usage_row(now - 3500, 12_000_000),
            a_usage_row(now - 2000, 10_000_000),
            a_usage_row(now - 1100, 25_000_000),
            a_usage_row(now - 300, 1000),
        ]),
    );

    let lines = Acts::announce_cap(&c, task).await;
    assert_eq!(
        lines,
        vec![
            format!("[usage] task {task} round 1 agent passed {CAP} prompt tokens"),
            format!("[usage] task {task} round 1 review passed {CAP} prompt tokens"),
        ],
        "the close alone writes the line, with no read of the usage: the agent round over the cap only as the sum of its two attempts, the review round over it on its own, the running round under it and the row outside every round left unlogged"
    );
    assert!(Acts::announce_cap(&c, task).await.is_empty(), "once per round, however many of the task's rounds close after it");
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_that_closes_while_the_gateway_cannot_answer_its_rows_logs_no_line_and_fails_nothing() {
    let (ws, c, fake) = a_fixture("usage-cap-unanswered").await;
    let task = "261222-cAp2";
    c.store.insert_task(&a_task(task, None)).unwrap();
    let agent = c.store.start_activity(task, "agent", Some(1)).unwrap();
    c.store.finish_activity(agent, 1.0, "done", None, None).unwrap();
    fake.rows_silent.lock().unwrap().insert(task.to_owned());
    assert!(Acts::announce_cap(&c, task).await.is_empty(), "a gateway that cannot answer is said on the log, and the close goes on");
    fake.rows_silent.lock().unwrap().clear();
    fake.rows.lock().unwrap().insert(task.to_owned(), json!([a_usage_row(chrono::Utc::now().timestamp(), 30_000_000)]));
    assert_eq!(
        Acts::announce_cap(&c, task).await,
        vec![format!("[usage] task {task} round 1 agent passed {CAP} prompt tokens")],
        "the next close of one of the task's rounds, or the next read of its usage, finds the round"
    );
    let _ = std::fs::remove_dir_all(ws.parent().unwrap());
}
