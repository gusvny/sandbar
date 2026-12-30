use super::*;
use crate::store::{READ_POOL_IDLE, READ_POOL_MAX};
use std::time::Instant;

const TASK: &str = "261222-rDp1";
const SESSION: &str = "261222-b0t1";
const CHAT: &str = "261222-cHt1";

fn descriptors_or_unmeasured(test: &str, path: &Path) -> Option<usize> {
    let counted = crate::descriptors_on(path);
    if counted.is_none() {
        eprintln!("unmeasured on this host: {test}: this process cannot list its own file descriptors, so the descriptors on {} are not counted", path.display());
    }
    counted
}

fn a_page_rows(store: &Store, d: &Path) {
    let mut row = an_owner_task(TASK, Some("host"), None, "quickdev");
    row.worktrees = json!([{"repo": "app", "branch": "main", "base_commit": "b", "commit": null}]);
    store.insert_task(&row).unwrap();
    let a = store.start_activity(TASK, "agent", Some(1)).unwrap();
    store.finish_activity(a, 1.5, "done", None, None).unwrap();
    a_bot_session(store, "demo", "nightwatch", SESSION);
    let data_dir = d.join("home");
    std::fs::create_dir_all(&data_dir).unwrap();
    crate::attachments::save(&data_dir, "chat", "demo", SESSION, "261222-aTTk", "image/png", b"png").unwrap();
    let row: crate::store::AttachmentRow = serde_json::from_value(json!({ "id": "261222-aTTk", "session_id": SESSION, "name": "paste.png", "media_type": "image/png", "bytes": 3, "created_at": crate::store::now() })).unwrap();
    store.insert_session_attachment(&row).unwrap();
}

fn a_read_page(store: &Store, d: &Path) {
    store.upsert_project("demo", "/w/demo").unwrap();
    a_page_rows(store, d);
}

fn the_read_page() -> Vec<String> {
    vec![
        format!("/v1/tasks/{TASK}"),
        format!("/v1/tasks/{TASK}/activities"),
        "/v1/tasks?project=demo".to_owned(),
        "/v1/sessions?project=demo".to_owned(),
        format!("/v1/sessions/{SESSION}"),
    ]
}

async fn the_page_answers_one_at_a_time(base: &str, page: &[String]) {
    for target in page {
        let (code, body) = get(base, target).await;
        assert_eq!(code, StatusCode::OK, "{target} answers, and the bot's transcript comes into being on its first read: {body}");
    }
}

async fn the_reads_answer(base: &str, page: &[String]) -> Vec<(StatusCode, String)> {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let answers = futures::future::join_all(page.iter().map(|target| {
        let http = http.clone();
        async move {
            let r = http.get(format!("{base}{target}")).send().await.unwrap();
            (r.status(), r.text().await.unwrap())
        }
    }))
    .await;
    for (target, (code, body)) in page.iter().zip(&answers) {
        assert_eq!(*code, StatusCode::OK, "{target} answers: {body}");
    }
    answers
}

async fn a_turn_stream(http: &reqwest::Client, base: &str, text: &str) -> (String, String) {
    let mut r = http.post(format!("{base}/v1/sessions/{CHAT}/messages")).json(&json!({ "text": text })).send().await.unwrap();
    let content_type = r.headers().get(axum::http::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    assert_eq!(r.status(), StatusCode::OK, "the message opened a turn");
    let mut out = Vec::new();
    while let Ok(Some(frame)) = tokio::time::timeout(Duration::from_secs(60), r.chunk()).await.expect("the turn ended within a minute") {
        out.extend_from_slice(&frame);
    }
    (content_type, String::from_utf8_lossy(&out).into_owned())
}

fn get_off_the_runtime(base: &str, target: &str) -> std::io::Result<(Duration, String)> {
    let t0 = Instant::now();
    let authority = base.trim_start_matches("http://");
    let mut socket = std::net::TcpStream::connect(authority)?;
    socket.set_read_timeout(Some(Duration::from_secs(30)))?;
    std::io::Write::write_all(&mut socket, format!("GET {target} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n").as_bytes())?;
    let mut answer = String::new();
    std::io::Read::read_to_string(&mut socket, &mut answer)?;
    Ok((t0.elapsed(), answer))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loop_of_the_api_reads_and_a_turn_stream_leaves_no_connection_checked_out_and_the_descriptors_within_the_cap() {
    const TEST: &str = "a_loop_of_the_api_reads_and_a_turn_stream_leaves_no_connection_checked_out_and_the_descriptors_within_the_cap";
    let f = round_fixture("api-read-loop");
    let store = f.store.clone();
    a_page_rows(&store, &f.d);
    a_chat_session(&f, CHAT);
    store.set_session_permission(CHAT, "read-only").unwrap();
    let gateway = a_fake_gateway_answering_after(Duration::ZERO).await;
    let state = an_api_state(&f.d, store.clone(), &gateway).await;
    let base = served(state.clone()).await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let page = the_read_page();
    the_page_answers_one_at_a_time(&base, &page).await;
    the_reads_answer(&base, &page).await;
    let (content_type, stream) = a_turn_stream(&http, &base, "what is in the repository?").await;
    assert!(content_type.starts_with("text/event-stream") && stream.contains("event: done\n"), "the first turn streams to its end: {content_type} {stream}");
    let before = store.db_connections();
    assert_eq!((before.open, before.idle), (before.idle + 1, before.idle), "a quiet store holds no reader checked out, only the writer and the idle ones: {before:?}");
    let mut next = 0;
    for i in 0..20 {
        state.events.push(TASK, "task", json!({"i": i}));
        next += 1;
        let (code, body) = get(&base, &format!("/v1/events?since={}", next - 1)).await;
        assert_eq!(code, StatusCode::OK, "the event page answers: {body}");
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["events"].as_array().unwrap().len(), 1, "the page carries the event just pushed: {body}");
        let answers = the_reads_answer(&base, &page).await;
        let view = serde_json::from_str::<Value>(&answers[4].1).unwrap();
        assert_eq!(view["attachments"].as_array().unwrap().len(), 1, "the session view carries its attachment: {}", answers[4].1);
        let (content_type, stream) = a_turn_stream(&http, &base, "and now?").await;
        assert!(content_type.starts_with("text/event-stream") && stream.contains("event: done\n"), "turn {i} streams to its end: {content_type} {stream}");
    }
    let after = store.db_connections();
    assert_eq!((after.open, after.idle), (after.idle + 1, after.idle), "after 20 rounds every read has given its connection back: {after:?}");
    assert!(after.idle <= READ_POOL_IDLE, "the pool kept no more than its idle readers: {after:?}");
    assert!(after.idle >= before.idle, "the pool is no smaller than before: {before:?} then {after:?}");
    match descriptors_or_unmeasured(TEST, &f.d.join("home").join("sandbar.db")) {
        Some(open) => {
            eprintln!("{TEST}: after 20 rounds {:?}, {} descriptors on the database file", store.db_connections(), open);
            assert!(open <= READ_POOL_MAX + 1, "descriptors on the database file after the loop: {open}, the cap is {}", READ_POOL_MAX + 1)
        }
        None => {}
    }
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_reader_cannot_block_the_api_and_a_full_pool_is_refused_within_its_wait() {
    let d = crate::test_dir("api-read-stall");
    let store = Store::open(&d.join("home")).unwrap();
    a_read_page(&store, &d);
    let state = a_quiet_api_state(&d, store.clone()).await;
    let base = served(state.clone()).await;
    let page = the_read_page();
    the_page_answers_one_at_a_time(&base, &page).await;
    let mut stalled: Vec<_> = (0..READ_POOL_MAX - 2).map(|_| store.hold_a_reader().unwrap()).collect();
    the_reads_answer(&base, &page).await;
    let status = get(&base, "/v1/status").await;
    assert_eq!(status.0, StatusCode::OK, "{}", status.1);
    let db = &serde_json::from_str::<Value>(&status.1).unwrap()["memory"]["db"];
    assert_eq!(db["cap"], json!(READ_POOL_MAX + 1), "the status names the cap: {db}");
    let (open, idle) = (db["open"].as_u64().unwrap(), db["idle"].as_u64().unwrap());
    assert_eq!((open - idle, db["waiting"].as_u64().unwrap()), (READ_POOL_MAX as u64 - 1, 0), "the status counts the stalled readers, and the writer, as the connections not idle, and nothing waiting: {db}");

    store.set_read_wait(Duration::from_millis(300));
    for _ in 0..2 {
        stalled.push(store.hold_a_reader().unwrap());
    }
    let t0 = Instant::now();
    let (code, body) = get(&base, &format!("/v1/tasks/{TASK}/activities")).await;
    assert!(t0.elapsed() < Duration::from_secs(30), "the API answers within its wait, it does not hang: {:?}", t0.elapsed());
    assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR, "a read with no connection to serve it is refused: {body}");
    assert!(body.contains(&format!("all {READ_POOL_MAX} read connections are checked out")) && body.contains("300 ms"), "the refusal names the pool and the wait: {body}");
    let t0 = Instant::now();
    let (code, body) = get(&base, &format!("/v1/tasks/{TASK}")).await;
    assert!(t0.elapsed() < Duration::from_secs(30), "the task view answers within its wait too: {:?}", t0.elapsed());
    assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR, "the task view answers a store that refused its read as the store's refusal, not as a task that does not exist: {body}");
    assert!(body.contains(&format!("all {READ_POOL_MAX} read connections are checked out")) && body.contains("300 ms"), "the task view's refusal names the pool and the wait: {body}");
    drop(stalled);
    the_reads_answer(&base, &page).await;
    let (code, _) = get(&base, "/v1/tasks/261222-noPe").await;
    assert_eq!(code, StatusCode::NOT_FOUND, "a task that is not there is a not-found, once the store can be read");
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_store_call_at_a_full_pool_is_refused_at_once_and_leaves_the_workers_to_the_api() {
    const TEST: &str = "a_turn_store_call_at_a_full_pool_is_refused_at_once_and_leaves_the_workers_to_the_api";
    const WORKERS: usize = 2;
    let d = crate::test_dir("api-read-turn-stall");
    let store = Store::open(&d.join("home")).unwrap();
    a_read_page(&store, &d);
    let state = a_quiet_api_state(&d, store.clone()).await;
    let base = served(state.clone()).await;
    let page = the_read_page();
    the_page_answers_one_at_a_time(&base, &page).await;
    let (quiet, answer) = get_off_the_runtime(&base, "/v1/status").unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "a quiet pool: {answer}");

    let waited = Duration::from_secs(4);
    store.set_read_wait(waited);
    let stalled: Vec<_> = (0..READ_POOL_MAX).map(|_| store.hold_a_reader().unwrap()).collect();
    assert_eq!(store.db_connections(), crate::store::DbConnections { open: READ_POOL_MAX + 1, idle: 0, waiting: 0, cap: READ_POOL_MAX + 1 }, "every read connection is held: {:?}", store.db_connections());
    let turns: Vec<_> = (0..WORKERS)
        .map(|_| {
            let store = store.clone();
            tokio::spawn(async move {
                let t0 = Instant::now();
                let answer = <Store as sandbar_agent::SessionStore>::session_info(&store, SESSION);
                (t0.elapsed(), answer.map(|_| ()))
            })
        })
        .collect();
    let status = {
        let base = base.clone();
        std::thread::spawn(move || get_off_the_runtime(&base, "/v1/status"))
    };
    let mut refused = Vec::new();
    for turn in turns {
        refused.push(turn.await.unwrap());
    }
    let (full, answer) = status.join().unwrap().unwrap();

    for (took, answer) in &refused {
        let err = answer.as_ref().expect_err("a turn's read at a full pool is refused");
        assert!(*took < Duration::from_secs(1), "a turn's read at a full pool is refused at once, not after the {waited:?} wait: {took:?}");
        assert_eq!(err.downcast_ref::<crate::store::ReadersBusy>().map(|busy| (busy.open, busy.waited)), Some((READ_POOL_MAX, None)), "the refusal names the pool and says the read did not wait: {err:#}");
        assert!(err.to_string().contains("this read does not wait for one"), "{err}");
    }
    eprintln!("{TEST}: /v1/status took {quiet:?} on a quiet pool, and {full:?} while each of the {WORKERS} workers was asked for a turn's store call at the full pool");
    assert!(answer.starts_with("HTTP/1.1 200"), "the API answers while every worker is inside a turn's store call: {answer}");
    assert!(full < Duration::from_secs(2), "and at once, not after a waiting read gave its worker back: {full:?} (a quiet pool: {quiet:?})");
    assert_eq!(store.db_connections(), crate::store::DbConnections { open: READ_POOL_MAX + 1, idle: 0, waiting: 0, cap: READ_POOL_MAX + 1 }, "the refused reads left the pool as it was: {:?}", store.db_connections());
    drop(stalled);
    the_reads_answer(&base, &page).await;
    let _ = std::fs::remove_dir_all(&d);
}
