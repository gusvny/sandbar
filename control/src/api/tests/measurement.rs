    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 16)]
    #[ignore = "measurement; run with --ignored --nocapture"]
    async fn measure_the_five_list_endpoints_while_eight_agent_rounds_run() {
        let f = round_fixture("api-measure-agent-rounds");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let base = crate::project::git(&f.repo, &["rev-parse", "HEAD"]).unwrap();
        let role = crate::sessions::RoleSpec {
            id: "bot".into(),
            prompt: Some("You are the night watch.".into()),
            model: Some("deepseek-v4-pro".into()),
            thinking: Some("medium".into()),
            permission: Some("read-only".into()),
            ..Default::default()
        };
        let mut rounds: Vec<(crate::store::SessionRow, crate::sessions::SessionTurnInput)> = Vec::new();
        for i in 0..8 {
            let name = format!("bot{i}");
            let id = format!("261209-b{i:03}");
            a_bot_session(&f.store, "demo", &name, &id);
            let tip = a_branch(&f, &format!("bot/{name}"), &[(&format!("bot{i}.txt"), "the bot's work\n")], &format!("ticket 261209-b{i:03}: the bot's work"));
            let mut t = an_owner_task(&format!("261209-t{i:03}"), Some(&name), None, "quickdev");
            t.title = format!("the work of bot{i}");
            t.worktrees = json!([{"repo": "app", "branch": format!("bot/{name}"), "base_commit": base, "commit": tip}]);
            f.store.insert_task(&t).unwrap();
            let act = f.store.start_activity(&t.id, "agent", Some(1)).unwrap();
            f.store.finish_activity(act, 0.1, "done", None, None).unwrap();
            let row = f.store.session(&id).unwrap().unwrap();
            let input = crate::api::round_input(&row, &role, format!("\u{23f0} {name}\nthe suite is green"), None, "No uncommitted changes in app.".into(), "read-only".into(), &ws.to_string_lossy());
            rounds.push((row, input));
        }
        for i in 0..200 {
            let id = format!("261209-m{i:03}");
            f.store.insert_task(&task_row(&id)).unwrap();
            for r in 0..20 {
                let act = f.store.start_activity(&id, "verify:tests", Some(r)).unwrap();
                f.store.finish_activity(act, 0.1, "green", None, None).unwrap();
            }
        }

        let url = a_fake_gateway().await;
        let no_temporal = temporalio_client::callback_based::CallbackBasedGrpcService {
            callback: Arc::new(|_req| {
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
        let state = Arc::new(ApiState {
            store: f.store.clone(),
            events: EventLog::new(),
            temporal: temporalio_client::Client::new(connection, temporalio_client::ClientOptions::new("default").build()).unwrap(),
            gateway_ok: Default::default(),
            version: crate::version(),
            build: "test",
            gateway_proxy: String::new(),
            decided: Default::default(),
            running: Default::default(),
            gateway: crate::gateway::Gateway::with_proxy(&url, &url),
            data_dir: f.d.join("home"),
            work_cache: Default::default(),
            guide: sandbar_agent::guide::Guide::at(f.d.join("no-guide")),
        });

        async fn measure(state: &Arc<ApiState>, reps: usize) -> Vec<(&'static str, Vec<f64>)> {
            let mut out: Vec<(&'static str, Vec<f64>)> = Vec::new();
            fn take(out: &mut Vec<(&'static str, Vec<f64>)>, name: &'static str, ms: f64) {
                match out.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, xs)) => xs.push(ms),
                    None => out.push((name, vec![ms])),
                }
            }
            for _ in 0..reps {
                let t = std::time::Instant::now();
                let r = tokio::time::timeout(Duration::from_secs(20), list_projects(State(state.clone()))).await.expect("projects answered, never timed out");
                assert_eq!(r.status(), StatusCode::OK);
                take(&mut out, "projects", t.elapsed().as_secs_f64() * 1000.0);
                let t = std::time::Instant::now();
                let r = tokio::time::timeout(Duration::from_secs(20), list_sessions(State(state.clone()), Query(SessionsQuery::default()))).await.expect("sessions answered, never timed out");
                assert_eq!(r.status(), StatusCode::OK);
                take(&mut out, "sessions", t.elapsed().as_secs_f64() * 1000.0);
                let t = std::time::Instant::now();
                let r = tokio::time::timeout(Duration::from_secs(20), list_bots(State(state.clone()), Query(BotQuery { project: None }))).await.expect("bots answered, never timed out");
                assert_eq!(r.status(), StatusCode::OK);
                take(&mut out, "bots", t.elapsed().as_secs_f64() * 1000.0);
                let t = std::time::Instant::now();
                let r = tokio::time::timeout(Duration::from_secs(20), list_tasks(State(state.clone()), Query(ListQuery { project: None, state: None, tags: None, limit: Some(40) }))).await.expect("tasks answered, never timed out");
                assert_eq!(r.status(), StatusCode::OK);
                take(&mut out, "tasks", t.elapsed().as_secs_f64() * 1000.0);
                let t = std::time::Instant::now();
                let r = tokio::time::timeout(Duration::from_secs(20), list_tasks(State(state.clone()), Query(ListQuery { project: None, state: None, tags: None, limit: Some(100) }))).await.expect("the stress page answered, never timed out");
                assert_eq!(r.status(), StatusCode::OK);
                take(&mut out, "tasks-100", t.elapsed().as_secs_f64() * 1000.0);
                let t = std::time::Instant::now();
                let r = tokio::time::timeout(Duration::from_secs(20), get_task(State(state.clone()), AxumPath("261209-m007".to_owned()))).await.expect("a task detail answered, never timed out");
                assert_eq!(r.status(), StatusCode::OK);
                take(&mut out, "task", t.elapsed().as_secs_f64() * 1000.0);
            }
            out
        }
        fn p95(results: &[(&'static str, Vec<f64>)], name: &str) -> f64 {
            let mut xs = results.iter().find(|(n, _)| *n == name).map(|(_, xs)| xs.clone()).unwrap_or_default();
            assert!(!xs.is_empty(), "{name} was measured");
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            xs[((xs.len() as f64 - 1.0) * 0.95).round() as usize]
        }
        fn report(label: &str, results: &[(&'static str, Vec<f64>)]) {
            for (name, xs) in results {
                let mut xs = xs.clone();
                xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let at = |q: f64| xs[((xs.len() as f64 - 1.0) * q).round() as usize];
                eprintln!("MEASURE {label} {name}: p50 {:.3} ms, p95 {:.3} ms, max {:.3} ms", at(0.5), at(0.95), *xs.last().unwrap());
            }
        }
        async fn expired_bots(state: &Arc<ApiState>) -> f64 {
            state.work_cache.lock().unwrap().clear();
            let t = std::time::Instant::now();
            let r = tokio::time::timeout(Duration::from_secs(20), list_bots(State(state.clone()), Query(BotQuery { project: None }))).await.expect("bots answered, never timed out");
            assert_eq!(r.status(), StatusCode::OK);
            t.elapsed().as_secs_f64() * 1000.0
        }

        eprintln!("MEASURE idle bots-expired (work cache dropped): {:.3} ms", expired_bots(&state).await);
        let idle = measure(&state, 20).await;
        report("idle", &idle);

        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut running = Vec::new();
        for (row, input) in rounds {
            let (store, turns, gateway, data, stop) = (f.store.clone(), state.running.clone(), state.gateway.clone(), f.d.join("home"), stop.clone());
            let (sid, project, info) = (row.id.clone(), row.project.clone(), crate::agent_runtime::SessionInfo::from(&row));
            let completed = completed.clone();
            running.push(tokio::spawn(async move {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    match turns.claim(&sid, &project).await {
                        Ok(_) => {
                            let outcome = crate::sessions::run_turn(&store, &gateway, &turns, &info, &data, &input, Vec::new(), |_| {}).await;
                            if outcome.status == "done" {
                                completed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            } else {
                                eprintln!("MEASURE eight-rounds a round of {sid} ended {:?}: {:?}", outcome.status, outcome.error);
                            }
                            let _ = crate::sessions::finish_turn_async(&store, &sid, &outcome, None, &input.model).await;
                            turns.release(&sid).await;
                        }
                        Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                    }
                }
            }));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        eprintln!("MEASURE eight-rounds bots-expired (work cache dropped): {:.3} ms", expired_bots(&state).await);
        let busy = measure(&state, 40).await;
        report("eight-rounds", &busy);
        let budget = if cfg!(debug_assertions) { 250.0 } else { 100.0 };
        for name in ["tasks", "bots"] {
            let value = p95(&busy, name);
            assert!(value < budget, "{name} under eight rounds: p95 {value:.3} ms is under the {budget} ms this build's acceptance asks for");
        }

        a_chat_session(&f, "261209-p0St");
        f.store.set_session_permission("261209-p0St", "read-only").unwrap();
        let posted = tokio::time::timeout(
            Duration::from_secs(20),
            post_message(State(state.clone()), AxumPath("261209-p0St".to_owned()), Json(PostMessage { text: "how is it going?".into(), attachments: Vec::new() })),
        )
        .await
        .expect("a message posted while eight rounds run is answered, not timed out");
        assert_eq!(posted.status(), StatusCode::OK, "a message is accepted while eight rounds run");
        use futures::StreamExt as _;
        let mut stream = posted.into_body().into_data_stream();
        let started = tokio::time::timeout(Duration::from_secs(20), stream.next()).await.expect("the accepted message's turn starts").expect("a frame").expect("a readable frame");
        eprintln!("MEASURE eight-rounds posted-message: first frame {} bytes", started.len());
        loop {
            match tokio::time::timeout(Duration::from_secs(60), stream.next()).await {
                Ok(Some(_)) => continue,
                Ok(None) => break,
                Err(_) => panic!("the accepted message's turn did not finish in 60 s"),
            }
        }
        assert!(state.running.get("261209-p0St").await.is_none(), "the turn released its session");
        let row = f.store.session("261209-p0St").unwrap().unwrap();
        let rows = crate::sessions::session_messages_read(&f.store, &row).await.unwrap();
        assert!(rows.iter().any(|m| m.role == "assistant"), "the accepted message was answered: {rows:?}");

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for r in running {
            let _ = r.await;
        }
        let done = completed.load(std::sync::atomic::Ordering::Relaxed);
        eprintln!("MEASURE eight-rounds {done} agent rounds ran to their end in this process");
        assert!(done >= 8, "eight agent rounds really ran in this process while the endpoints were measured: {done}");
        let _ = std::fs::remove_dir_all(&f.d);
    }
