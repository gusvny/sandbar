use super::*;
use crate::api::bots::{bot_work_from, work_shared, worktree_dirs, worktree_lines};

fn a_chat_message(session: &str, text: String) -> crate::store::SessionMessageRow {
    crate::store::SessionMessageRow {
        meter: None,
        id: 0,
        session_id: session.into(),
        at: crate::store::now(),
        role: "user".into(),
        text,
        source: None,
        model: None,
        status: Some("queued".into()),
        usage: None,
        turns: None,
        context: None,
        history_cap: None,
        history_dropped: None,
        attachments: None,
        tool_calls: None,
        permission: None,
    }
}

fn seed_heavy_tasks(f: &RoundFixture, closed_main_count: usize) -> (String, String) {
    let bot_tip = a_branch(f, "bot/nightwatch", &[("bot.txt", "bot work\n")], "ticket 261229-aAaa: bot work on the branch");
    let main_tip = a_branch(f, "main", &[("main.txt", "main moved\n")], "ticket 261229-bBbb: main moved on");
    let base = crate::project::git(&f.repo, &["rev-parse", "main~1"]).unwrap();
    let mut tasks: Vec<TaskRow> = Vec::new();
    for i in 0..closed_main_count {
        let mut t = an_owner_task(&format!("closed-main-{i:04}"), Some("someone"), Some("completed"), "quickdev");
        t.title = format!("closed unrelated task {i}");
        t.desc = "unrelated closed description payload ".repeat(220);
        t.worktrees = json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null}]);
        tasks.push(t);
    }
    for i in 0..24 {
        let mut t = an_owner_task(&format!("closed-bot-{i:04}"), Some("nightwatch"), Some("completed"), "quickdev");
        t.title = format!("bot branch task {i:02}");
        t.desc = "bot closed task description payload ".repeat(220);
        t.worktrees = json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": base, "commit": bot_tip}]);
        t.created_at = format!("2026-12-29T00:{i:02}:00Z");
        tasks.push(t);
    }
    for i in 0..12 {
        let mut t = an_owner_task(&format!("open-owned-{i:04}"), Some(if i % 2 == 0 { "nightwatch" } else { "watcher" }), None, "quickdev");
        t.worktrees = json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": base, "commit": null}]);
        tasks.push(t);
    }
    let writer = f.store.lock_writer();
    let tx = writer.unchecked_transaction().unwrap();
    for t in &tasks {
        tx.execute(
            "INSERT INTO task(id, project, created_by, owner, created_at, tags, title, desc, spec_files, model_overrides, workflow, workflow_id, worktrees, rounds, close_state, modified_at, interrupts, bases)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            rusqlite::params![
                t.id, t.project, t.created_by, t.owner, t.created_at, t.tags.to_string(), t.title, t.desc,
                t.spec_files.to_string(), t.model_overrides.to_string(), t.workflow, t.workflow_id,
                t.worktrees.to_string(), t.rounds, t.close_state, t.modified_at, t.interrupts, Option::<String>::None,
            ],
        ).unwrap();
    }
    for (idx, t) in tasks.iter().enumerate() {
        for n in 0..4 {
            let (kind, status, result) = if n == 0 && t.id.starts_with("closed-bot") {
                ("land", "red", Some(json!({"repo": "app", "commit": bot_tip}).to_string()))
            } else if n == 1 && t.id.starts_with("closed-main") && idx % 3 == 0 {
                ("land", "red", Some(json!({"repo": "app", "commit": bot_tip}).to_string()))
            } else {
                ("agent", "ok", None)
            };
            for copy in 0..3 {
                tx.execute(
                    "INSERT INTO activity(task_id, kind, round, started_at, status, result, attempt) VALUES (?1,?2,1,?3,?4,?5,?6)",
                    rusqlite::params![t.id, kind, crate::store::now(), status, result, copy as i64 + 1],
                ).unwrap();
            }
        }
    }
    tx.commit().unwrap();
    drop(writer);
    (bot_tip, main_tip)
}

#[tokio::test]
async fn the_lightweight_work_query_returns_narrow_rows_and_matches_the_full_read_semantics() {
    let f = round_fixture("api-bot-work-lightweight");
    a_bot_session(&f.store, "demo", "nightwatch", "261229-bt01");
    a_bot_session(&f.store, "demo", "watcher", "261229-bt02");
    seed_heavy_tasks(&f, 820);

    let open_id = "open-owned-0000".to_owned();
    let ws = f.d.join("ws");
    let wt = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(&open_id), &open_id, "app");
    let base = crate::project::git(&f.repo, &["rev-parse", "main~1"]).unwrap();
    crate::worktrees::create(&f.repo, &wt, &base).unwrap();
    std::fs::write(wt.join("draft.rs"), "fn draft() {}\n").unwrap();

    let state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let all_full = f.store.tasks(Some("demo"), None, 1000).unwrap();
    assert_eq!(all_full.len(), 857, "the fixture holds 856 seeded tasks plus the fixture's own task");
    let full_desc_bytes: usize = all_full.iter().map(|t| t.desc.len()).sum();
    assert!(full_desc_bytes > 5_000_000, "the old projection would have dragged {full_desc_bytes} bytes of descriptions");

    let narrow = f.store.bot_work_tasks("demo").unwrap();
    assert!(narrow.len() < 60, "the lightweight SQL filter leaves the 820 unrelated closed rows out, got {}", narrow.len());

    let shared = work_shared(&state, "demo", std::time::Instant::now()).await;
    let legacy_red_raw = f.store.activities_of_tasks_with(&all_full.iter().map(|t| t.id.clone()).collect::<Vec<_>>(), "land", "red").unwrap();
    let mut legacy_red: std::collections::HashMap<String, Vec<(String, String)>> = std::collections::HashMap::new();
    for (id, rows) in &legacy_red_raw {
        for row in rows {
            if let Some(res) = &row.result {
                if let (Some(r), Some(c)) = (res.get("repo").and_then(Value::as_str), res.get("commit").and_then(Value::as_str)) {
                    legacy_red.entry(id.clone()).or_default().push((r.to_owned(), c.to_owned()));
                }
            }
        }
    }
    let legacy_tasks: Vec<crate::store::BotWorkTask> = all_full.iter().map(|t| crate::store::BotWorkTask {
        id: t.id.clone(), title: t.title.clone(), owner: t.owner.clone(), close_state: t.close_state.clone(), worktrees: t.worktrees.clone(),
    }).collect();
    let busy = f.store.work_in_flight("demo");
    let mut legacy_uncommitted = std::collections::HashMap::new();
    for t in legacy_tasks.iter().filter(|t| t.close_state.is_none() && t.owner.is_some()) {
        let lines: u64 = worktree_dirs(&ws, t).filter_map(|dir| worktree_lines(&dir, busy)).sum();
        legacy_uncommitted.insert(t.id.clone(), lines);
    }
    assert!(legacy_uncommitted.get("open-owned-0000").copied().unwrap_or(0) > 0, "the fixture's real uncommitted line is counted");

    let legacy_shared = WorkShared {
        project: shared.project.clone(),
        declared: shared.declared.clone(),
        repos: shared.repos.clone(),
        tasks: legacy_tasks,
        red_lands: legacy_red,
        task_uncommitted: legacy_uncommitted,
        as_of: shared.as_of.clone(),
    };
    for name in ["nightwatch", "watcher"] {
        assert_eq!(shared.task_uncommitted, legacy_shared.task_uncommitted, "per-task uncommitted lines match the full task read for {name}");
        assert_eq!(bot_work_from(&shared, name), bot_work_from(&legacy_shared, name), "the lightweight work payload matches the legacy full-task payload for {name}");
    }
    let new_work = bot_work_from(&shared, "nightwatch");
    let branch_tasks = new_work["tasks"].as_array().unwrap();
    assert_eq!(branch_tasks.len(), 24, "the 24 tasks on the branch tip are listed, never the 820 unrelated closed tasks");
    assert!(branch_tasks.iter().all(|t| t["red"] == json!(true)), "red landings still come from real activity results: {branch_tasks:?}");
    assert_eq!(new_work["repos"], json!([{"repo": "app", "ahead": 1, "behind": 1}]), "ahead/behind on the branch matches git: {new_work}");
    let _ = std::fs::remove_dir_all(&f.d);
}

async fn run_bot_hammer(waves: usize, per_wave: usize, label: &str) {
    let f = round_fixture(&format!("api-bot-hammer-{label}"));
    a_bot_session(&f.store, "demo", "nightwatch", "261229-hm01");
    a_bot_session(&f.store, "demo", "watcher", "261229-hm02");
    for i in 0..6 {
        a_bot_session(&f.store, "demo", &format!("sentinel{i}"), &format!("261229-hs{i:02}"));
    }
    seed_heavy_tasks(&f, 820);
    let state = a_quiet_api_state(&f.d, f.store.clone()).await;

    state.work_cache.lock().unwrap().clear();
    let before = state.work_cache.lock().unwrap().computation_count();
    let cold_start = std::time::Instant::now();
    let mut cold_join = tokio::task::JoinSet::new();
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(per_wave));
    for _ in 0..per_wave {
        let s = state.clone();
        let b = barrier.clone();
        cold_join.spawn(async move {
            b.wait().await;
            let started = std::time::Instant::now();
            let resp = list_bots(State(s), Query(BotQuery { project: Some("demo".into()) })).await;
            (resp.status(), started.elapsed(), response_json(resp).await)
        });
    }
    let mut cold_max = Duration::ZERO;
    let mut cold_count = 0;
    while let Some(res) = cold_join.join_next().await {
        let (status, elapsed, body) = res.unwrap();
        assert_eq!(status, StatusCode::OK, "cold concurrent /v1/bots must answer 200, body {body}");
        assert!(body.as_array().map(|a| a.len() == 8).unwrap_or(false), "all 8 bots are returned: {body}");
        cold_max = cold_max.max(elapsed);
        cold_count += 1;
    }
    let cold_computes = state.work_cache.lock().unwrap().computation_count() - before;
    eprintln!("[stress {label}] cold burst: {cold_count} concurrent requests in {:?}, max latency {cold_max:?}, work computations {cold_computes}", cold_start.elapsed());
    assert_eq!(cold_computes, 1, "single-flight runs one shared computation for {cold_count} concurrent cold-cache requests, got {cold_computes}");
    assert!(cold_max < Duration::from_secs(2), "cold shared /v1/bots burst max latency {cold_max:?} exceeds 2s");

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let chat_failures = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let chat_rounds = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let max_chat_ms = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut workers = tokio::task::JoinSet::new();
    for w in 0..6 {
        let store = f.store.clone();
        let stop = stop.clone();
        let failures = chat_failures.clone();
        let max_ms = max_chat_ms.clone();
        let rounds_done = chat_rounds.clone();
        workers.spawn(async move {
            let mut n = 0;
            while n < 24 || !stop.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                let m = a_chat_message("261229-hm01", format!("chat send {w}-{n} {}", "payload ".repeat(20)));
                let started = std::time::Instant::now();
                let write = tokio::time::timeout(Duration::from_secs(3), store.blocking().run(move |st| st.insert_session_message(&m))).await;
                let ok = matches!(write, Ok(Ok(Ok(_))));
                if !ok {
                    failures.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                let project = "demo".to_owned();
                let read = tokio::time::timeout(Duration::from_secs(3), store.blocking().run(move |st| st.tasks(Some(&project), None, 25))).await;
                if !matches!(read, Ok(Ok(Ok(_)))) {
                    failures.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                let ms = started.elapsed().as_millis() as u64;
                max_ms.fetch_max(ms, std::sync::atomic::Ordering::Relaxed);
                rounds_done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
    }

    let mut total_requests = cold_count;
    let mut overall_max = cold_max;
    for wave in 0..waves {
        let mut join = tokio::task::JoinSet::new();
        for _ in 0..per_wave {
            let s = state.clone();
            join.spawn(async move {
                let started = std::time::Instant::now();
                let resp = list_bots(State(s), Query(BotQuery { project: Some("demo".into()) })).await;
                (resp.status(), started.elapsed(), response_json(resp).await)
            });
        }
        while let Some(res) = join.join_next().await {
            let (status, elapsed, body) = res.unwrap();
            assert_eq!(status, StatusCode::OK, "hammer wave {wave} returned {status}: {body}");
            assert!(body.as_array().map(|a| a.len() == 8).unwrap_or(false), "hammer wave {wave} returned full bot list");
            overall_max = overall_max.max(elapsed);
            total_requests += 1;
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    while workers.join_next().await.is_some() {}
    let computes = state.work_cache.lock().unwrap().computation_count() - before;
    let chat_fails = chat_failures.load(std::sync::atomic::Ordering::Relaxed);
    let max_chat = Duration::from_millis(max_chat_ms.load(std::sync::atomic::Ordering::Relaxed));
    eprintln!("[stress {label}] {total_requests} requests ({waves} waves x {per_wave}): computes {computes}, max bots latency {overall_max:?}, max chat write+read roundtrip {max_chat:?}, chat failures {chat_fails}");
    assert!(chat_rounds.load(std::sync::atomic::Ordering::Relaxed) >= 144, "chat workers really overlapped the hammer");
    assert_eq!(chat_fails, 0, "chat writes and ordinary store reads never time out or error during the bots hammer");
    assert!(overall_max < Duration::from_secs(2), "overall max /v1/bots latency {overall_max:?} stays well inside 2s");
    assert!(max_chat < Duration::from_secs(3), "chat DB operations stay responsive ({max_chat:?})");
    assert!(computes <= waves.max(1), "recomputation is coalesced ({computes} computations for {total_requests} requests), not once per request");
    assert!(computes * 10 < total_requests, "computations {computes} are far fewer than requests {total_requests}");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn hammering_the_bots_handler_with_64_concurrent_requests_starves_no_chat_or_reader() {
    run_bot_hammer(6, 64, "gate").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
#[ignore = "manual load harness: cargo test -p sandbar-ctl bot_work_stress -- --ignored --nocapture"]
async fn manual_heavy_bots_hammer() {
    run_bot_hammer(40, 128, "manual").await;
}
