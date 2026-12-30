    use super::*;
    use prost::Message as _;
    use temporalio_client::callback_based::{CallbackBasedGrpcService, GrpcRequest, GrpcSuccessResponse};
    use temporalio_client::tonic::Status;
    use temporalio_common::protos::temporal::api::{
        common::v1::WorkflowExecution,
        enums::v1::WorkflowExecutionStatus as ProtoStatus,
        workflow::v1::WorkflowExecutionInfo,
        workflowservice::v1::{DescribeWorkflowExecutionRequest, DescribeWorkflowExecutionResponse, RequestCancelWorkflowExecutionRequest, RequestCancelWorkflowExecutionResponse},
    };

    #[derive(Default)]
    pub(super) struct ATemporal {
        cancelled: std::sync::Mutex<Vec<(String, String)>>,
        described: std::sync::Mutex<Vec<String>>,
    }

    impl ATemporal {
        async fn answer(self: Arc<Self>, req: GrpcRequest) -> Result<GrpcSuccessResponse, Status> {
            let headers = reqwest::header::HeaderMap::new();
            match req.rpc.as_str() {
                "GetSystemInfo" => Err(Status::unimplemented("Method temporal.api.workflowservice.v1.WorkflowService/GetSystemInfo is unimplemented")),
                "RequestCancelWorkflowExecution" => {
                    let r = RequestCancelWorkflowExecutionRequest::decode(req.proto).map_err(|e| Status::internal(e.to_string()))?;
                    let e = r.workflow_execution.unwrap_or_default();
                    self.cancelled.lock().unwrap().push((e.workflow_id.clone(), r.reason.clone()));
                    Ok(GrpcSuccessResponse { headers, proto: RequestCancelWorkflowExecutionResponse::default().encode_to_vec() })
                }
                "DescribeWorkflowExecution" => {
                    let r = DescribeWorkflowExecutionRequest::decode(req.proto).map_err(|e| Status::internal(e.to_string()))?;
                    let e = r.execution.unwrap_or_default();
                    self.described.lock().unwrap().push(e.workflow_id.clone());
                    let info = WorkflowExecutionInfo { execution: Some(WorkflowExecution { workflow_id: e.workflow_id, run_id: e.run_id }), status: ProtoStatus::Canceled as i32, ..Default::default() };
                    Ok(GrpcSuccessResponse { headers, proto: DescribeWorkflowExecutionResponse { workflow_execution_info: Some(info), ..Default::default() }.encode_to_vec() })
                }
                other => Err(Status::unimplemented(format!("a test does not answer {other}"))),
            }
        }
    }

    pub(super) async fn a_cancel_state(f: &BotFixture, temporal: Arc<ATemporal>) -> Arc<ApiState> {
        let service = CallbackBasedGrpcService {
            callback: Arc::new(move |req: GrpcRequest| {
                let temporal = temporal.clone();
                Box::pin(async move { temporal.answer(req).await })
            }),
        };
        let connection = temporalio_client::Connection::connect(
            temporalio_client::ConnectionOptions::new(url::Url::parse("http://127.0.0.1:1").unwrap()).service_override(service).dns_load_balancing(None).build(),
        )
        .await
        .unwrap();
        Arc::new(ApiState {
            store: f.store.clone(),
            events: crate::events::EventLog::new(),
            temporal: temporalio_client::Client::new(connection, temporalio_client::ClientOptions::new("default").build()).unwrap(),
            gateway_ok: Default::default(),
            version: crate::version(),
            build: "test",
            gateway_proxy: String::new(),
            decided: Default::default(),
            running: Default::default(),
            gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"),
            data_dir: f.data_dir.clone(),
            work_cache: Default::default(),
            guide: crate::guide::Guide::at(f.d.join("no-guide")),
        })
    }

    async fn an_owned_task_with_work(f: &BotFixture, id: &str, owner: &str) -> (String, std::path::PathBuf) {
        let repo = f.d.join("ws/app");
        let base = git_at(&repo, &["rev-parse", "HEAD"]);
        std::fs::create_dir_all(f.d.join("ws/.sandbar/runs").join(id).join("run")).unwrap();
        let worktree = task_worktree_of(f, id);
        std::fs::write(worktree.join("work.rs"), format!("fn work() {{}}\n{}", id.to_uppercase())).unwrap();
        commit_at(&worktree, &format!("ticket {id}: the work"));
        let head = git_at(&worktree, &["rev-parse", "HEAD"]);
        f.store
            .insert_task(&TaskRow {
                id: id.into(), project: "demo".into(), created_by: owner.into(), owner: Some(owner.into()), created_at: crate::store::now(),
                tags: json!([]), title: format!("title {id}"), desc: format!("desc {id}"), spec_files: json!([]), model_overrides: json!({}),
                workflow: "quickdev".into(), workflow_id: Some(format!("task-{id}")),
                worktrees: json!([{"repo": "app", "branch": crate::types::bot_branch(owner), "base_commit": base, "commit": null}]),
                rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            })
            .unwrap();
        (head, worktree)
    }

    #[tokio::test]
    async fn a_bot_cancels_its_own_open_task_from_its_session_the_way_the_cancel_route_does() {
        let f = bot_fixture("session-tools-bot-cancel");
        let temporal = Arc::new(ATemporal::default());
        let state = a_cancel_state(&f, temporal.clone()).await;
        let id = "261205-cnlT";
        let (head, worktree) = an_owned_task_with_work(&f, id, "nightwatch").await;
        let ctx = BotActionToolContext::control(state.clone(), f.nightwatch.clone(), RoundStarter::Itself);

        let v = ctx.run(&BotActionArgs::Cancel { task: id.into() }).await.unwrap();
        assert_eq!((v["action"].as_str(), v["task"].as_str(), v["by"].as_str(), v["cancelled_by"].as_str()), (Some("cancel"), Some(id), Some("nightwatch"), Some("nightwatch")), "{v}");
        assert!(v["line_error"].is_null(), "{v}");
        let line = v["recorded"].as_str().unwrap();
        assert!(line.starts_with(&format!("nightwatch cancelled {id}: closed canceled, its history written, ")) && ends_with_clock(line), "{line}");
        assert_eq!(v["view"]["state"], "closed");
        assert_eq!(v["view"]["close_state"], "canceled", "{}", v["view"]);
        assert_eq!(v["view"]["reason"], format!("cancelled through {}", cancel::THROUGH), "the record says how it was cancelled");
        assert_eq!(v["view"]["history_error"], Value::Null, "{}", v["view"]);

        let t = f.store.task(id).unwrap().unwrap();
        assert_eq!(t.close_state.as_deref(), Some("canceled"));
        let kept = &t.worktrees[0];
        assert_eq!((kept["kept"].clone(), kept["kept_branch"].as_str(), kept["kept_commit"].as_str()), (json!(true), Some(format!("sandbar/{id}").as_str()), Some(head.as_str())), "the work is kept on the task's branch: {kept}");
        let repo = f.d.join("ws/app");
        assert_eq!(git_at(&repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/sandbar/{id}")]), head, "the kept branch is at the worktree's last commit");
        assert!(!worktree.exists(), "the worktree is removed once its work is kept");
        let md = std::fs::read_to_string(v["view"]["history"].as_str().unwrap()).unwrap();
        assert!(md.contains("- close_state: **canceled**"), "{md}");
        assert!(md.contains(&format!("- canceled because: cancelled through {}", cancel::THROUGH)), "{md}");
        assert!(md.contains(&format!("- Work kept on branch sandbar/{id} in app at {head}")), "{md}");
        let close = f.store.activities_of(id).unwrap().into_iter().find(|a| a.kind == "close").expect("the close row");
        assert_eq!((close.status.as_deref(), close.result.as_ref().unwrap()["actor"].as_str()), (Some("canceled"), Some("nightwatch")), "the bot is the actor on the record");
        let events = state.events.after(0);
        assert!(events.iter().any(|e| e.change["state"] == "cancel-requested" && e.change["actor"] == "nightwatch"), "{events:?}");
        assert!(events.iter().any(|e| e.change["state"] == "closed" && e.change["close_state"] == "canceled" && e.change["actor"] == "nightwatch"), "{events:?}");
        assert_eq!(temporal.cancelled.lock().unwrap().clone(), vec![(format!("task-{id}"), format!("cancelled through {}", cancel::THROUGH))], "the task's run is cancelled, as the route cancels it");
        assert_eq!(lines(&f, &f.nightwatch).await, vec![line.to_owned()], "one line in the bot's own session");

        let again = ctx.run(&BotActionArgs::Cancel { task: id.into() }).await.unwrap_err();
        assert_eq!((again.status, again.code), (axum::http::StatusCode::CONFLICT, "task-closed"), "{}", again.message);
        assert_eq!(temporal.cancelled.lock().unwrap().len(), 1, "a refused cancel reaches no run");

        let second = "261205-cnl2";
        an_owned_task_with_work(&f, second, "nightwatch").await;
        let tools = bot_action_tools(BotActionToolContext::control(state.clone(), f.nightwatch.clone(), RoundStarter::Person));
        let ok = call_async(&tools[0], json!({"action": "cancel", "task": second})).await.unwrap();
        assert_eq!((ok.details["by"].as_str(), ok.details["view"]["close_state"].as_str()), (Some("nightwatch"), Some("canceled")), "in a person's round too it is the bot's own decision, nobody relayed: {}", ok.details);
        assert_eq!(f.store.task(second).unwrap().unwrap().close_state.as_deref(), Some("canceled"));
        assert_eq!(lines(&f, &f.nightwatch).await.len(), 2);

        for (task, code) in [("261205-othR", "task-owned-by-another-bot"), ("261205-pErS", "task-owned-by-nobody"), ("261205-mErG", "merge-ticket-needs-a-person")] {
            let e = crate::api::cancel_as(&state, task, "nightwatch", cancel::THROUGH).await.unwrap_err();
            assert_eq!((e.status, e.code), (axum::http::StatusCode::FORBIDDEN, code), "{task}: the route refuses the same task by the same name: {}", e.message);
            assert_eq!(f.store.task(task).unwrap().unwrap().close_state, None, "{task}");
        }
        assert_eq!(temporal.cancelled.lock().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn cancel_is_refused_by_name_where_the_task_is_not_this_bots_and_nothing_reaches_the_cancel() {
        let f = bot_fixture("session-tools-bot-cancel-refusals");
        let cancelling = CancellingDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.cancelling = cancelling.clone();
        let forbidden = axum::http::StatusCode::FORBIDDEN;
        let cancel = |task: &str| BotActionArgs::Cancel { task: task.into() };
        refused_fault(ctx.run(&cancel("261205-othP")).await.unwrap_err(), forbidden, "task-in-another-project", &["cancel refused", "bot nightwatch is a bot of project \"demo\""]);
        refused_fault(ctx.run(&cancel("261205-othR")).await.unwrap_err(), forbidden, "task-owned-by-another-bot", &["cancel refused: task 261205-othR is owned by bot watcher: the owner is watcher; a bot acts only on its own tasks"]);
        refused_fault(ctx.run(&cancel("261205-pErS")).await.unwrap_err(), forbidden, "task-owned-by-nobody", &["cancel refused: task 261205-pErS is a person's task: the owner is nobody; a bot acts only on its own tasks"]);
        refused_fault(ctx.run(&cancel("261205-mErG")).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["cancel refused: task 261205-mErG is a merge ticket; bot nightwatch may not cancel it", crate::api::WHAT_A_BOT_HAS_ON_ITS_MERGE_TICKET]);
        refused_fault(ctx.run(&cancel("261205-mRgW")).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["cancel refused: task 261205-mRgW is a merge ticket; bot nightwatch may not cancel it"]);
        refused_fault(ctx.run(&cancel("261205-cloB")).await.unwrap_err(), axum::http::StatusCode::CONFLICT, "task-closed", &["cancel refused: task 261205-cloB is already closed (canceled)"]);
        refused_fault(ctx.run(&cancel("261205-nOnE")).await.unwrap_err(), axum::http::StatusCode::NOT_FOUND, "task-not-found", &["261205-nOnE"]);
        let chat = action_ctx(&f, &f.person, RoundStarter::Person, LandDouble::made());
        refused_fault(chat.run(&cancel("261205-pErS")).await.unwrap_err(), forbidden, "bot-action-not-a-bot", &["261205-p3rs is not a bot session"]);
        assert!(cancelling.cancelled().is_empty(), "a refusal reaches no cancel: {:?}", cancelling.cancelled());
        assert!(lines(&f, &f.nightwatch).await.is_empty(), "a refusal records nothing");
        assert!(ctx.events.after(0).is_empty(), "a refusal feeds no event");
        assert_eq!(f.store.task("261205-othR").unwrap().unwrap().close_state, None);
        assert_eq!(f.store.task("261205-pErS").unwrap().unwrap().close_state, None);

        let mut refusing = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        refusing.cancelling = CancellingDouble::refusing("task-not-started", "task 261205-ownT has no workflow yet");
        refused_fault(refusing.run(&cancel("261205-ownT")).await.unwrap_err(), axum::http::StatusCode::CONFLICT, "task-not-started", &["task 261205-ownT has no workflow yet"]);
        assert!(lines(&f, &f.nightwatch).await.is_empty(), "the route's refusal is relayed and records nothing");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn cancel_takes_one_task_id_and_nothing_else() {
        assert!(is_own("cancel"), "closing its own task is the bot's own decision, in any round");
        assert_eq!(BotActionArgs::parse(&json!({"action": "cancel", "task": " 261205-ownT "})).unwrap(), BotActionArgs::Cancel { task: "261205-ownT".into() });
        for (args, said) in [
            (json!({"action": "cancel"}), "cancel needs `task`: the id of this bot's own open task to close canceled"),
            (json!({"action": "cancel", "task": "   "}), "cancel needs `task`: the id of the task, not an empty one"),
            (json!({"action": "cancel", "task": "261205-ownT", "reason": "x"}), "`reason` does not belong to cancel; `reason` is for hand_over"),
        ] {
            let e = BotActionArgs::parse(&args).unwrap_err();
            assert_eq!((e.status, e.code), (axum::http::StatusCode::BAD_REQUEST, "bot-action-refused"), "{args}");
            assert!(e.message.contains(said), "{args}: {}", e.message);
        }
        assert_eq!(BotActionArgs::Cancel { task: "x".into() }.action(), "cancel");
    }
