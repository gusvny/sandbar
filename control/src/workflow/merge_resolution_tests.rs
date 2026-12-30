    use super::*;
    use crate::activities::rebase;
    use crate::session_tools::{BotActionArgs, BotActionPlan, TaskContinuing, bot_action_plan};
    use crate::store::{SessionRow, Store, TaskRow};
    use axum::extract::State;
    use axum::http::header;
    use axum::response::{IntoResponse, Response};
    use axum::routing::post;
    use axum::{Json, Router};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc as StdArc;

    const BOT: &str = "nightwatch";
    const BRANCH: &str = "bot/nightwatch";
    const RESOLVED: &str = "resolved: both sides\n";

    struct Ticket {
        d: PathBuf,
        ws: PathBuf,
        main: PathBuf,
        wt: PathBuf,
        task: String,
        store: Store,
        data_dir: PathBuf,
        tip: String,
        candidate: String,
    }

    fn g(dir: &Path, a: &[&str]) -> String {
        crate::project::git(dir, a).unwrap()
    }

    fn commit(dir: &Path, message: &str) -> String {
        g(dir, &["add", "-A"]);
        g(dir, &["-c", "user.name=Orca", "-c", "user.email=orca@bots.invalid", "commit", "-qm", message]);
        g(dir, &["rev-parse", "HEAD"])
    }

    fn ticket(tag: &str, id: &str) -> Ticket {
        let d = crate::test_dir(tag);
        let ws = d.join("ws");
        let main = ws.join("app");
        std::fs::create_dir_all(&main).unwrap();
        g(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(
            main.join("sandbar.project"),
            "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[roles.developer]\nagent = \"pi\"\nmodel = \"m\"\npermission = \"workspace-write\"\n",
        )
        .unwrap();
        std::fs::write(main.join("f"), "one").unwrap();
        commit(&main, "base");
        g(&main, &["checkout", "-q", "-b", BRANCH]);
        std::fs::write(main.join("f"), "the task\n").unwrap();
        std::fs::write(main.join("task-only"), "the task's own\n").unwrap();
        let candidate = commit(&main, "ticket 261214-abcD: the task's work");
        g(&main, &["checkout", "-q", "main"]);
        std::fs::write(main.join("f"), "main moved\n").unwrap();
        let tip = commit(&main, "main moved");
        std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
        let data_dir = d.join("home");
        let store = Store::open(&data_dir).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        let wt = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(id), id, "app");
        std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
        g(&main, &["worktree", "add", "--detach", "-q", &wt.to_string_lossy(), &candidate]);
        std::fs::create_dir_all(ws.join(".sandbar/runs").join(id).join("run")).unwrap();
        store
            .insert_task(&TaskRow {
                id: id.into(), project: "demo".into(), created_by: BOT.into(), owner: Some(BOT.into()), created_at: crate::store::now(),
                tags: json!(["merge"]), title: "merge bot/nightwatch".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
                workflow: crate::types::MERGE_WORKFLOW_NAME.into(), workflow_id: Some(format!("task-{id}")),
                worktrees: json!([{"repo": "app", "branch": "main", "base_commit": tip, "commit": null, "merge_source": BRANCH}]),
                rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            })
            .unwrap();
        Ticket { d, ws, main, wt, task: id.into(), store, data_dir, tip, candidate }
    }

    impl Ticket {
        fn ctx(&self) -> crate::activities::Ctx {
            crate::activities::Ctx {
                store: self.store.clone(),
                events: crate::events::EventLog::new(),
                gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"),
                gateway_proxy: String::new(),
                data_dir: self.data_dir.clone(),
            }
        }

        fn repo(&self) -> RepoTarget {
            RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: self.tip.clone(), worktree: self.wt.to_string_lossy().into_owned() }
        }

        fn rebase_in(&self, commit: &str) -> crate::types::RebaseIn {
            crate::types::RebaseIn { task: self.task.clone(), repo: self.repo(), commit: commit.to_owned(), base_branch: Some("main".to_owned()), round: 1 }
        }

        fn agent_in(&self) -> AgentIn {
            AgentIn { github_auth: None,
                task: self.task.clone(),
                project: "demo".into(),
                repo: self.repo(),
                repos: vec![self.repo()],
                declared_repos: vec!["app".into()],
                spec: merge_resolution_spec(&self.task, BRANCH, &[self.tip.clone()], &["f".to_owned()]),
                run_dir: self.ws.join(".sandbar/runs").join(&self.task).join("run").to_string_lossy().into_owned(),
                role: "developer".into(),
                model: Some("deepseek-v4-flash".into()),
                fallback: Vec::new(),
                declared_model: String::new(),
                thinking: "medium".into(),
                role_prompt: "You are a test role.".into(),
                permission: "read-only".into(),
                verifications: Vec::new(),
                verification_tools: Default::default(),
                checks_summary: None,
                round: 2,
                rework: true,
                resume: true,
                rebase_resolution: true,
                agent_timeout: None,
                agent_stall_s: crate::types::DEFAULT_AGENT_STALL_S,
                agent_token_budget: crate::types::DEFAULT_AGENT_TOKEN_BUDGET,
                agent_turn_budget: crate::types::DEFAULT_AGENT_TURN_BUDGET,
                build_cache: None,
            }
        }

        fn row(&self) -> TaskRow {
            self.store.task(&self.task).unwrap().unwrap()
        }
    }

    #[derive(Clone)]
    struct Fake {
        calls: StdArc<AtomicUsize>,
        wt: PathBuf,
    }

    async fn chat(State(st): State<Fake>, Json(_body): Json<Value>) -> Response {
        let n = st.calls.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            std::fs::write(st.wt.join("f"), RESOLVED).unwrap();
            let args = json!({"status": "done", "summary": "resolved f, both sides kept", "files_changed": ["f"], "verified": [], "not_verified": [], "open_questions": []});
            let tool = json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-1",
                "function": {"name": "final_report", "arguments": args.to_string()}
            }]}, "finish_reason": "tool_calls"}]});
            return ([(header::CONTENT_TYPE, "text/event-stream")], format!("data: {tool}\n\ndata: [DONE]\n\n")).into_response();
        }
        let text = json!({"choices": [{"delta": {"content": "done"}, "finish_reason": "stop"}]});
        ([(header::CONTENT_TYPE, "text/event-stream")], format!("data: {text}\n\ndata: [DONE]\n\n")).into_response()
    }

    async fn fake_gateway(wt: &Path) -> String {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route("/v1/chat/completions", post(chat)).with_state(Fake { calls: StdArc::new(AtomicUsize::new(0)), wt: wt.to_path_buf() });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        format!("http://{addr}")
    }

    async fn the_resolution_round(t: &Ticket) -> sandbar_agent::task_agent::RoundOut {
        let url = fake_gateway(&t.wt).await;
        let ctx = sandbar_agent::services::Ctx { store: t.store.clone(), gateway: crate::gateway::Gateway::with_proxy(&url, &url), data_dir: t.data_dir.clone() };
        let input = t.agent_in();
        tokio::time::timeout(Duration::from_secs(30), sandbar_agent::task_agent::run_round(&ctx, &input, "test-token", 2, None))
            .await
            .expect("the round ends")
            .unwrap()
    }

    fn a_bot_session(store: &Store, id: &str) -> SessionRow {
        let row = SessionRow {
            id: id.into(), project: "demo".into(), role: "nightwatch".into(), title: "nightwatch (demo)".into(),
            model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(), created_at: crate::store::now(),
            ended_at: None, agent_session: None, gateway_token_id: None, kind: "bot".into(), path: None,
            bot_name: Some(BOT.into()), bot_goal: Some("watch".into()), api_token_hash: None,
            history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        };
        store.insert_session(&row).unwrap();
        row
    }

    struct NoRunSays;

    #[async_trait::async_trait]
    impl TaskContinuing for NoRunSays {
        async fn continue_round(&self, _id: &str, _actor: &str) -> Result<Value, crate::api::ApiFault> {
            unreachable!("resolve_rebase asks the run nothing")
        }
        async fn run_says(&self, _t: &TaskRow) -> Option<WaitKind> {
            None
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_merge_ticket_s_rebase_stops_on_one_file_the_round_resolves_it_without_staging_and_the_ticket_then_finishes_the_rebase_by_itself() {
        let t = ticket("merge-resolution-by-itself", "261214-mRsA");
        let stopped = crate::activities::Acts::rebase_step(&t.ctx(), t.rebase_in(&t.candidate)).unwrap();
        assert_eq!((stopped.outcome.as_str(), stopped.conflicts.clone()), ("conflict", vec!["f".to_owned()]), "{stopped:?}");
        assert!(rebase::in_progress(&t.wt).unwrap(), "the ticket leaves its rebase stopped in the worktree for the round");
        assert_eq!(g(&t.wt, &["diff", "--name-only", "--diff-filter=U"]), "f");
        let row = t.row();
        assert_eq!((row.worktrees[0]["rebase_from"].clone(), row.worktrees[0]["base_commit"].clone()), (json!(t.candidate), json!(t.tip)), "the conflict is noted on the ticket: {}", row.worktrees[0]);

        let out = the_resolution_round(&t).await;
        assert_eq!(out.status, "done", "the round that resolved the file and staged nothing is done, never failed for the rebase under way: {:?}", out.report);
        assert!(out.commit.is_none(), "nothing is committed on a stopped rebase");
        assert_eq!(out.report["files_changed"], json!(["f"]), "{:?}", out.report);
        assert_eq!(out.report["staged"], json!(["f"]), "the control plane staged the resolved path: {:?}", out.report);
        assert_eq!(g(&t.wt, &["diff", "--name-only", "--diff-filter=U"]), "", "no unmerged path is left");
        assert_eq!(g(&t.wt, &["status", "--porcelain"]), "M  f\nA  task-only", "the resolution is staged");
        assert_eq!(rebase::Left::of(&t.wt).unwrap(), rebase::Left::default(), "what the rebase's continue asks holds");
        assert!(rebase::in_progress(&t.wt).unwrap(), "the rebase itself is the control plane's to continue");
        assert_eq!(g(&t.wt, &["rev-parse", "HEAD"]), t.tip, "HEAD did not move");

        let gone_on = crate::activities::Acts::rebase_step(&t.ctx(), t.rebase_in(&t.candidate)).unwrap();
        assert_eq!(gone_on.outcome, "rebased", "the ticket goes on by itself: its next step continues the rebase from what was staged: {gone_on:?}");
        let head = g(&t.wt, &["rev-parse", "HEAD"]);
        assert_eq!(gone_on.new_commit.as_deref(), Some(head.as_str()), "{gone_on:?}");
        assert_eq!(gone_on.reason.as_deref().unwrap().contains("the rebase that was left in this worktree ran to its end"), true, "{}", gone_on.reason.as_deref().unwrap());
        assert_eq!(g(&t.wt, &["rev-parse", "HEAD~1"]), t.tip, "the task's commit sits on main's tip");
        assert_eq!(g(&t.wt, &["show", "HEAD:f"]), RESOLVED.trim_end(), "the staged resolution is what the rebased commit holds");
        assert_eq!(g(&t.wt, &["show", "HEAD:task-only"]), "the task's own");
        assert_eq!(g(&t.wt, &["log", "-1", "--format=%an%n%s"]), "Orca\nticket 261214-abcD: the task's work", "the author and the subject are the commit's own");
        assert_eq!(g(&t.wt, &["status", "--porcelain"]), "", "nothing is left staged or modified");
        assert!(!rebase::in_progress(&t.wt).unwrap(), "the rebase is over");
        assert_eq!(g(&t.main, &["rev-parse", &format!("refs/heads/{BRANCH}")]), head, "the bot's branch follows its rebased work");
        assert_eq!(g(&t.main, &["rev-parse", "refs/heads/main"]), t.tip, "main did not move");
        let row = t.row();
        assert_eq!((row.worktrees[0]["merge_source_commit"].clone(), row.worktrees[0]["base_commit"].clone()), (json!(head), json!(t.tip)), "the candidate the ticket verifies is the rebased commit: {}", row.worktrees[0]);
        assert!(row.worktrees[0].get("rebase_from").is_none() && row.worktrees[0].get("rebase_stopped_at").is_none(), "nothing is left of the stop: {}", row.worktrees[0]);
        let _ = std::fs::remove_dir_all(&t.d);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn after_that_round_the_bot_s_resolve_rebase_is_no_longer_refused_for_paths_left_and_finishes_the_rebase() {
        let t = ticket("merge-resolution-resolve-rebase", "261214-mRsB");
        let stopped = crate::activities::Acts::rebase_step(&t.ctx(), t.rebase_in(&t.candidate)).unwrap();
        assert_eq!(stopped.outcome, "conflict", "{stopped:?}");
        let out = the_resolution_round(&t).await;
        assert_eq!(out.status, "done", "{:?}", out.report);
        assert_eq!(out.report["staged"], json!(["f"]), "{:?}", out.report);

        let session = a_bot_session(&t.store, "261214-nGhT");
        let plan = bot_action_plan(&t.store, &session, BOT, &BotActionArgs::ResolveRebase { task: t.task.clone() }, &NoRunSays).await.unwrap();
        let BotActionPlan::ResolveRebase { pending, merge, .. } = plan else { panic!("resolve_rebase is planned: {plan:?}") };
        assert!(merge, "the ticket is the bot's own branch's");
        assert_eq!((pending.len(), pending[0].repo.as_str()), (1, "app"), "nothing is left that the old refusal (rebase-paths-left) named: {pending:?}");
        let finished = rebase::finish_stopped(&pending[0].worktree, pending[0].stopped_at.as_deref()).unwrap();
        assert_eq!(finished.outcome, "rebased", "{finished:?}");
        let head = g(&t.wt, &["rev-parse", "HEAD"]);
        assert_eq!(finished.new_commit.as_deref(), Some(head.as_str()));
        assert_eq!(g(&t.wt, &["show", "HEAD:f"]), RESOLVED.trim_end());
        assert!(!rebase::in_progress(&t.wt).unwrap());
        let told = crate::activities::Acts::rebase_step(&t.ctx(), t.rebase_in(&t.candidate)).unwrap();
        assert_eq!((told.outcome.as_str(), told.new_commit.as_deref()), ("rebased", Some(head.as_str())), "told of it, the ticket's own step sees the rebase that ran to its end and moves the branch: {told:?}");
        assert_eq!(g(&t.main, &["rev-parse", &format!("refs/heads/{BRANCH}")]), head);
        assert_eq!(t.row().worktrees[0]["merge_source_commit"].clone(), json!(head));
        let _ = std::fs::remove_dir_all(&t.d);
    }
