    use super::*;

    #[cfg(test)]
    mod task_rows;
    #[cfg(test)]
    mod worktrees;
    #[cfg(test)]
    mod rounds;
    #[cfg(test)]
    mod workflows;
    #[cfg(test)]
    mod bots;
    #[cfg(test)]
    mod pr_delivery;
    mod pr_delivery_batch;
    mod pr_delivery_v2;
    #[cfg(test)]
    mod hand_over;
    #[cfg(test)]
    mod merge_tickets;
    #[cfg(test)]
    mod sessions;
    #[cfg(test)]
    mod session_queue;
    #[cfg(test)]
    mod session_context;
    #[cfg(test)]
    mod measurement;
    #[cfg(test)]
    mod bot_work;
    #[cfg(test)]
    mod bot_work_stress;
    #[cfg(test)]
    mod quiet_polls;
    #[cfg(test)]
    mod decisions;
    #[cfg(test)]
    mod beside;
    #[cfg(test)]
    mod reports;
    #[cfg(test)]
    mod usage;
    #[cfg(test)]
    mod reopen;
    #[cfg(test)]
    mod queue;
    #[cfg(test)]
    mod session_reopen;
    #[cfg(test)]
    mod settings;
    #[cfg(test)]
    mod memory;
    #[cfg(test)]
    mod connections;

    use axum::body::to_bytes;
    use self::reports::{get, served};

    async fn response_json(r: Response) -> Value {
        let body = to_bytes(r.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn row(id: i64, kind: &str, status: Option<&str>, result: Value) -> crate::store::ActivityRow {
        crate::store::ActivityRow {
            id,
            task_id: "t".into(),
            kind: kind.into(),
            round: Some(1),
            started_at: String::new(),
            elapsed_s: Some(0.0),
            tokens: None,
            turns: None,
            status: status.map(str::to_owned),
            result: Some(result),
            attempts: None,
            reason: None,
            attempt: Some(1),
        }
    }

    fn agent_row(id: i64, status: Option<&str>, report: Value) -> crate::store::ActivityRow {
        row(id, "agent", status, json!({"status": status, "commit": null, "report": report}))
    }

    fn review_row(id: i64, status: &str, blocking: usize) -> crate::store::ActivityRow {
        let findings: Vec<Value> = (0..blocking)
            .map(|i| json!({"blocking": true, "title": format!("finding {i}"), "detail": "the detail", "spec_quote": "the spec", "reproduction": "how to see it", "file": "src/lib.rs", "line": 12}))
            .collect();
        row(id, "review", Some(status), json!({"kind": "review", "status": status, "blocking": blocking, "non_blocking": 0, "findings": findings, "report": {"summary": "looked at it"}}))
    }

    fn wait(id: i64) -> crate::store::ActivityRow {
        row(id, "approval", None, Value::Null)
    }

    fn decided(id: i64, decision: &str) -> crate::store::ActivityRow {
        let status = match decision {
            "continue" => "continued",
            "approve" => "approved",
            _ => "rejected",
        };
        row(id, "approval", Some(status), json!({"decision": decision}))
    }

    fn task_row(id: &str) -> TaskRow {
        TaskRow {
            id: id.into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "the task".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: None,
            worktrees: json!([]), rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }
    }

    fn clean_review_rows(from: i64) -> Vec<crate::store::ActivityRow> {
        vec![
            agent_row(from, Some("done"), json!({"summary": "did it"})),
            row(from + 1, "verify:tests", Some("green"), json!({"verdict": "green"})),
            review_row(from + 2, "done", 0),
            wait(from + 3),
        ]
    }

    const QUOTA_429: &str = r#"agent: http error 429: {"error":{"code":"1308","message":"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18"}}"#;

    const OLDER_RUN: Option<&str> = Some("approval");

    fn run_says(waiting_for: Option<&str>) -> Option<WaitKind> {
        said_by_run(Some(&json!({"state": "awaiting_ruling", "waiting_approval": true, "waiting_for": waiting_for})))
    }

    fn merge_ticket_row(id: &str) -> TaskRow {
        TaskRow { workflow: crate::types::MERGE_WORKFLOW_NAME.into(), ..task_row(id) }
    }

    fn declaration(text: &str) -> LoadedProject {
        LoadedProject {
            name: "demo".into(),
            workspace: "/nowhere".into(),
            file: "/nowhere/sandbar.project".into(),
            repo: "app".into(),
            commit: "0".into(),
            branch: "main".into(),
            file_text: text.into(), declaration: String::new(),
            overrides: Vec::new(),
            project: crate::project::parse_project(text).unwrap(),
            origins: BTreeMap::new(),
            origin_files: BTreeMap::new(),
        }
    }

    const DECLARATION: &str = r#"
version = 1
name = "demo"
[[repositories]]
id = "app"
branch = "main"
mode = "fast-forward"
[workflows.quickdev]
definition = "builtin.quickdev"
approve = "landing"
[workflows.merge]
definition = "builtin.merge"
approve = "landing"
[[verifications]]
id = "tests"
repo = "app"
run = "./gate.sh"
"#;

    const NEWER_DECLARATION: &str = r#"
version = 1
name = "demo"
[[repositories]]
id = "app"
branch = "main"
mode = "fast-forward"
[[repositories]]
id = "gateway"
branch = "main"
mode = "fast-forward"
[workflows.quickdev]
definition = "builtin.quickdev"
approve = "landing"
[workflows.merge]
definition = "builtin.release-check"
approve = "landing"
[[verifications]]
id = "tests"
repo = "app"
run = "./gate.sh"
[[verifications]]
id = "x-check"
tool = "builtin.not-there"
repo = "*"
[[verifications]]
id = "gateway-check"
tool = "builtin.gate"
repo = "gateway"
"#;

    fn session_with_token(store: &Store, id: &str, ended: bool) -> String {
        let token = crate::sessions::new_api_token();
        let hash = crate::sessions::api_token_hash(&token);
        store.insert_session(&crate::store::SessionRow {
            id: id.into(),
            project: "demo".into(),
            role: "developer".into(),
            title: format!("Title {id}"),
            model: "deepseek-v4-flash".into(),
            thinking: "medium".into(),
            permission: "workspace-write".into(),
            history_window: None,
            history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
            created_at: crate::store::now(),
            ended_at: ended.then(crate::store::now),
            agent_session: None,
            gateway_token_id: None,
            kind: "chat".into(),
            path: None,
            bot_name: None,
            bot_goal: None,
            api_token_hash: Some(hash),
        }).unwrap();
        token
    }

    fn twelve_repository_workspace(tag: &str) -> (PathBuf, Store) {
        let d = crate::test_dir(tag);
        let ws = d.join("ws");
        let ids = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "knowledge"];
        let mut declaration = String::from("version = 1\nname = \"demo\"\n");
        for id in ids {
            let repo = ws.join(id);
            std::fs::create_dir_all(&repo).unwrap();
            let g = |args: &[&str]| crate::project::git(&repo, args).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(repo.join("f"), format!("{id}\n")).unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
            declaration.push_str(&format!("[[repositories]]\nid = \"{id}\"\nbranch = \"main\"\nmode = \"fast-forward\"\n"));
        }
        declaration.push_str("[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[roles.developer]\nagent = \"pi\"\nmodel = \"m\"\npermission = \"workspace-write\"\n");
        std::fs::write(ws.join("knowledge/sandbar.project"), declaration).unwrap();
        std::os::unix::fs::symlink("knowledge/sandbar.project", ws.join("sandbar.project")).unwrap();
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        (ws, store)
    }

    fn new_task(repos: Vec<String>) -> NewTask {
        NewTask { jira: None, project: "demo".into(), title: "t".into(), desc: "d".into(), spec_files: Vec::new(), tags: Vec::new(), model_overrides: Value::Null, workflow: None, repos, created_by: "host".into(), owner: None }
    }

    fn land_only_workspace(tag: &str) -> (PathBuf, Store) {
        let d = crate::test_dir(tag);
        let ws = d.join("ws");
        let mut declaration = String::from("version = 1\nname = \"demo\"\n");
        for id in ["app", "knowledge"] {
            let repo = ws.join(id);
            std::fs::create_dir_all(&repo).unwrap();
            let g = |args: &[&str]| crate::project::git(&repo, args).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(repo.join("f"), format!("{id}\n")).unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
            declaration.push_str(&format!("[[repositories]]\nid = \"{id}\"\nbranch = \"main\"\nmode = \"fast-forward\"\n"));
        }
        declaration.push_str("[workflows.record]\ndefinition = \"builtin.land-only\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[roles.developer]\nagent = \"pi\"\nmodel = \"m\"\npermission = \"workspace-write\"\n");
        std::fs::write(ws.join("knowledge/sandbar.project"), declaration).unwrap();
        std::os::unix::fs::symlink("knowledge/sandbar.project", ws.join("sandbar.project")).unwrap();
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        (ws, store)
    }

    fn a_land_only_task(owner: Option<&str>) -> NewTask {
        NewTask { jira: None, project: "demo".into(), title: "Fix the README".into(), desc: "A doc line the bot wrote by hand.".into(), spec_files: Vec::new(), tags: Vec::new(), model_overrides: Value::Null, workflow: Some("record".into()), repos: vec!["app".into(), "knowledge".into()], created_by: owner.unwrap_or("host").into(), owner: owner.map(str::to_owned) }
    }

    fn a_task_that_records_no_worktree(id: &str, created_by: &str, owner: Option<&str>) -> TaskRow {
        TaskRow {
            id: id.into(), project: "demo".into(), created_by: created_by.into(), owner: owner.map(str::to_owned),
            created_at: crate::store::now(), tags: json!([]), title: "t".into(), desc: "d".into(),
            spec_files: json!([]), model_overrides: json!({}), workflow: "quickdev".into(), workflow_id: None,
            worktrees: json!([]), rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }
    }

    fn loaded_at(ws: &Path) -> LoadedProject {
        LoadedProject {
            name: "demo".into(),
            workspace: ws.to_string_lossy().into_owned(),
            file: ws.join("knowledge/sandbar.project").to_string_lossy().into_owned(),
            repo: "knowledge".into(),
            commit: String::new(),
            branch: "main".into(),
            file_text: String::new(), declaration: String::new(),
            overrides: Vec::new(),
            project: crate::project::ProjectFile {
                version: 1,
                name: "demo".into(),
                repositories: vec![
                    crate::project::Repository { id: "app".into(), branch: "main".into(), mode: "fast-forward".into() },
                    crate::project::Repository { id: "knowledge".into(), branch: "main".into(), mode: "fast-forward".into() },
                ],
                workflows: BTreeMap::new(),
                verifications: Vec::new(),
                roles: json!({}),
                sessions: None,
                bots: None,
                knowledges: Vec::new(),
                history_as_knowledge: None,
            },
            origins: BTreeMap::new(),
            origin_files: BTreeMap::new(),
        }
    }

    fn workspace_with_root_file(tag: &str, model: &str) -> PathBuf {
        let d = crate::test_dir(tag);
        let ws = d.join("ws");
        let repo = ws.join("app");
        std::fs::create_dir_all(repo.join("roles")).unwrap();
        let g = |args: &[&str]| crate::project::git(&repo, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(
            repo.join("sandbar.project"),
            "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[roles.developer]\nprompt = \"roles/developer.md\"\nagent = \"pi\"\nmodel = \"repo-model\"\nfallback = [\"deepseek-v4-flash\"]\npermission = \"workspace-write\"\n",
        )
        .unwrap();
        std::fs::write(repo.join("roles/developer.md"), "the task role prompt\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        std::fs::write(ws.join("sandbar.project"), format!("include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"{model}\"\n")).unwrap();
        ws
    }

    struct RoundFixture {
        d: PathBuf,
        repo: PathBuf,
        wt: PathBuf,
        run_dir: PathBuf,
        task: String,
        store: Store,
        ctx: crate::activities::Ctx,
    }

    fn round_fixture(tag: &str) -> RoundFixture {
        let d = crate::test_dir(tag);
        let ws = d.join("ws");
        let repo = ws.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("sandbar.project"), "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n").unwrap();
        std::fs::write(repo.join("f"), "one").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&["rev-parse", "HEAD"]);
        std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
        let task = "261202-stpX".to_owned();
        let run_dir = ws.join(".sandbar/runs").join(&task).join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let wt = crate::types::task_worktree_dir(run_dir.parent().unwrap(), &task, "app");
        crate::worktrees::create(&repo, &wt, &base).unwrap();
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        store.insert_task(&TaskRow {
            id: task.clone(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null}]),
            rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let ctx = crate::activities::Ctx {
            store: store.clone(), events: EventLog::new(), gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"),
            gateway_proxy: String::new(), data_dir: d.join("home"),
        };
        RoundFixture { d, repo, wt, run_dir, task, store, ctx }
    }

    fn round_running() -> Value {
        json!({"state": "running", "detail": "run_agent", "round_active": true})
    }

    fn branch_tip(f: &RoundFixture) -> Option<String> {
        crate::project::git(&f.repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/sandbar/{}", f.task)]).ok()
    }


    fn transcript_with_a_tool_running(at: i64) -> Vec<String> {
        vec![
            "{\"kind\":\"header\",\"version\":4,\"id\":\"261202-stpX-agent-1\",\"createdAt\":0,\"cwd\":\"/nowhere\",\"progressFormat\":\"assistant-progress-v1\"}".to_owned(),
            format!(
                "{{\"kind\":\"entry\",\"lane\":\"main\",\"type\":\"message\",\"id\":\"a1\",\"seq\":1,\"parentId\":null,\"timestamp\":{at},\"message\":{{\"kind\":\"assistant\",\"role\":\"assistant\",\"content\":[{{\"type\":\"toolCall\",\"id\":\"c1\",\"name\":\"edit\",\"arguments\":{{\"path\":\"g.rs\"}}}}],\"api\":\"openai-completions\",\"provider\":\"sandbar-gateway\",\"model\":\"glm-5.4\",\"usage\":{{\"input\":1000,\"output\":50,\"cacheRead\":64,\"cacheWrite\":0,\"totalTokens\":1114,\"cost\":{{\"total\":0.0}}}},\"stopReason\":\"tooluse\",\"timestamp\":{at}}}}}"
            ),
            format!(
                "{{\"kind\":\"record\",\"type\":\"tool_started\",\"id\":\"r1\",\"seq\":2,\"lane\":\"main\",\"timestamp\":{},\"runId\":\"run\",\"assistantEntryId\":\"a1\",\"toolIndex\":0,\"toolCallId\":\"c1\",\"toolName\":\"edit\",\"effectiveArgs\":{{\"path\":\"g.rs\"}},\"resultEntryId\":\"x\",\"replay\":\"never\"}}",
                at + 10
            ),
        ]
    }

    fn three_workflows() -> LoadedProject {
        LoadedProject {
            name: "demo".into(),
            workspace: String::new(), file: String::new(), repo: "app".into(), commit: String::new(), branch: "main".into(), file_text: String::new(), declaration: String::new(),
            project: project::parse_project(
                "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[workflows.record]\ndefinition = \"builtin.land-only\"\n[workflows.merge]\ndefinition = \"builtin.merge\"\napprove = \"landing\"\n",
            )
            .unwrap(),
            overrides: Vec::new(),
            origins: BTreeMap::new(),
            origin_files: BTreeMap::new(),
        }
    }

    fn decision_task(id: &str, close_state: Option<&str>, workflow_id: Option<&str>) -> TaskRow {
        TaskRow {
            id: id.into(),
            project: "demo".into(),
            created_by: "host".into(),
            owner: None,
            created_at: crate::store::now(),
            tags: json!([]),
            title: "t".into(),
            desc: "d".into(),
            spec_files: json!([]),
            model_overrides: json!({}),
            workflow: "quickdev".into(),
            workflow_id: workflow_id.map(str::to_owned),
            worktrees: json!([]),
            rounds: 0,
            close_state: close_state.map(str::to_owned),
            modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }
    }

    fn a_bot_session(store: &Store, project: &str, name: &str, id: &str) {
        store
            .insert_session(&crate::store::SessionRow {
                id: id.into(),
                project: project.into(),
                role: "nightwatch".into(),
                title: format!("{name} ({project})"),
                model: "m".into(),
                thinking: "medium".into(),
                permission: "workspace-write".into(),
                history_window: None,
                history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
                created_at: crate::store::now(),
                ended_at: None,
                agent_session: None,
                gateway_token_id: None,
                kind: "bot".into(),
                path: None,
                bot_name: Some(name.into()),
                bot_goal: Some("watch".into()),
                api_token_hash: None,
            })
            .unwrap();
    }

    fn an_owner_task(id: &str, owner: Option<&str>, close: Option<&str>, workflow: &str) -> TaskRow {
        TaskRow {
            id: id.into(), project: "demo".into(), created_by: owner.unwrap_or("host").into(), owner: owner.map(str::to_owned),
            created_at: crate::store::now(), tags: json!([]), title: format!("title {id}"), desc: format!("desc {id}"),
            spec_files: json!([]), model_overrides: json!({}), workflow: workflow.into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": "b", "commit": null}]),
            rounds: 1, close_state: close.map(str::to_owned), modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }
    }

    fn a_branch(f: &RoundFixture, branch: &str, files: &[(&str, &str)], message: &str) -> String {
        let g = |a: &[&str]| crate::project::git(&f.repo, a).unwrap();
        if crate::activities::rebase::branch_exists(&f.repo, branch).unwrap() {
            g(&["checkout", "-q", branch]);
        } else {
            g(&["checkout", "-q", "-b", branch]);
        }
        for (p, text) in files {
            std::fs::write(f.repo.join(p), text).unwrap();
        }
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", message]);
        let tip = g(&["rev-parse", "HEAD"]);
        g(&["checkout", "-q", "main"]);
        tip
    }

    async fn a_quiet_api_state(d: &Path, store: Store) -> Arc<ApiState> {
        an_api_state(d, store, "http://127.0.0.1:1").await
    }

    async fn an_api_state(d: &Path, store: Store, gateway_admin: &str) -> Arc<ApiState> {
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
        let state = ApiState {
            store,
            events: EventLog::new(),
            temporal: temporalio_client::Client::new(connection, temporalio_client::ClientOptions::new("default").build()).unwrap(),
            gateway_ok: Default::default(),
            version: crate::version(),
            build: "test",
            gateway_proxy: String::new(),
            decided: Default::default(),
            running: Default::default(),
            gateway: crate::gateway::Gateway::new(gateway_admin),
            data_dir: d.join("home"),
            work_cache: Default::default(),
            guide: sandbar_agent::guide::Guide::at(d.join("no-guide")),
        };
        Arc::new(state)
    }

    fn a_chat_session(f: &RoundFixture, id: &str) {
        a_chat_session_titled(f, id, "a chat");
    }

    fn a_chat_session_titled(f: &RoundFixture, id: &str, title: &str) {
        f.store
            .insert_session(&crate::store::SessionRow {
                id: id.into(),
                project: "demo".into(),
                role: "developer".into(),
                title: title.into(),
                model: "deepseek-v4-flash".into(),
                thinking: "medium".into(),
                permission: "workspace-write".into(),
                history_window: None,
                history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
                created_at: crate::store::now(),
                ended_at: None,
                agent_session: None,
                gateway_token_id: None,
                kind: "chat".into(),
                path: None,
                bot_name: None,
                bot_goal: None,
                api_token_hash: None,
            })
            .unwrap();
    }

    fn a_chat_session_at(f: &RoundFixture, id: &str, path: &Path) {
        f.store
            .insert_session(&crate::store::SessionRow {
                id: id.into(),
                project: "demo".into(),
                role: "developer".into(),
                title: format!("chat {id}"),
                model: "deepseek-v4-flash".into(),
                thinking: "medium".into(),
                permission: "workspace-write".into(),
                history_window: None,
                history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
                created_at: crate::store::now(),
                ended_at: None,
                agent_session: None,
                gateway_token_id: None,
                kind: "chat".into(),
                path: Some(path.to_string_lossy().into_owned()),
                bot_name: None,
                bot_goal: None,
                api_token_hash: None,
            })
            .unwrap();
    }

    fn a_transcript_line(seq: i64, id: &str, parent: &Value, at: i64, message: &rpi_agent::AgentMessage) -> String {
        serde_json::to_string(&json!({
            "kind": "entry",
            "lane": "main",
            "type": "message",
            "id": id,
            "seq": seq,
            "parentId": parent,
            "timestamp": at,
            "message": serde_json::to_value(message).unwrap(),
        }))
        .unwrap()
    }

    async fn write_a_transcript(data_dir: &Path, workspace: &Path, id: &str, turns: usize, answer: &str, broken: bool) -> PathBuf {
        let path = crate::sessions::chat_transcript_path(data_dir, "demo", id);
        crate::sessions::create_transcript(&path, id, workspace).await.unwrap();
        let mut text = std::fs::read_to_string(&path).unwrap();
        let mut lines: Vec<String> = Vec::new();
        let mut parent = Value::Null;
        let (mut seq, mut at) = (1i64, 1_000i64);
        let assistant = |text: String, at: i64| {
            let mut reply = rpi_ai::types::AssistantMessage::empty(rpi_ai::types::Api::OpenaiCompletions, "sandbar-gateway", "deepseek-v4-flash", at);
            reply.content = vec![rpi_ai::types::Content::text(text)];
            reply.stop_reason = rpi_ai::types::StopReason::Stop;
            rpi_agent::AgentMessage::Assistant(Box::new(reply))
        };
        for n in 0..turns {
            let question = rpi_agent::AgentMessage::User(rpi_ai::types::UserMessage::new(
                rpi_ai::types::UserContent::Text(format!("question {n} of a long conversation: {}", "the same words again and again ".repeat(80))),
                at,
            ));
            lines.push(a_transcript_line(seq, &format!("q{n}"), &parent, at, &question));
            parent = json!(format!("q{n}"));
            (seq, at) = (seq + 1, at + 1);
            lines.push(a_transcript_line(seq, &format!("a{n}"), &parent, at, &assistant(format!("answer {n}"), at)));
            parent = json!(format!("a{n}"));
            (seq, at) = (seq + 1, at + 1);
        }
        lines.push(a_transcript_line(seq, "last-q", &parent, at, &rpi_agent::AgentMessage::User(rpi_ai::types::UserMessage::new(rpi_ai::types::UserContent::Text("the last question".to_owned()), at))));
        parent = json!("last-q");
        (seq, at) = (seq + 1, at + 1);
        lines.push(a_transcript_line(seq, "last", &parent, at, &assistant(answer.to_owned(), at)));
        if broken {
            lines.insert(lines.len() / 2, "the writer died here: this line is not an entry".to_owned());
        }
        text.push_str(&lines.join("\n"));
        text.push('\n');
        std::fs::write(&path, text).unwrap();
        path
    }

    fn a_chat_session_with_an_image(f: &RoundFixture, id: &str) -> String {
        a_chat_session(f, id);
        let attachment = format!("{id}-p1");
        f.store
            .insert_session_attachment(&crate::store::AttachmentRow {
                id: attachment.clone(),
                session_id: id.into(),
                name: "paste.png".into(),
                media_type: "image/png".into(),
                bytes: 4,
                created_at: crate::store::now(),
                from: crate::attachments::PERSON.to_owned(),
                note: None,
                source: None,
            })
            .unwrap();
        attachment
    }

    fn every_session_store_call<S: sandbar_agent::services::SessionStore>(store: &S, data_dir: &Path, task: &str) {
        let info = store.session_info("261209-b0tA").unwrap().expect("the bot's row");
        assert_eq!((info.id.as_str(), info.project.as_str()), ("261209-b0tA", "demo"));
        assert!(store.sessions_without_path("chat").unwrap().is_empty());
        assert!(store.project_workspace("demo").is_some(), "the project's workspace");
        assert!(store.session_messages("261209-b0tA").unwrap().is_empty());
        store.set_session_path("261209-b0tA", "/nowhere/transcript.jsonl").unwrap();
        store.set_session_token("261209-b0tA", "tok-1").unwrap();
        store.set_session_model("261209-b0tA", "deepseek-v4-flash").unwrap();
        store.image_blocks(data_dir, "bot", "demo", "261209-b0tA", &[]);
        store.upsert_task_round_transcript("261209-rNd1", task, "demo", "reviewer", "m", "review", "/nowhere/r.jsonl", "sess-r").unwrap();
        store.upsert_task_transcript(task, "demo", "developer", "m", "/nowhere/t.jsonl", "sess-t").unwrap();
        assert!(store.task_record(task).unwrap().is_object(), "the record the round hands over");
    }

    async fn a_fake_gateway() -> String {
        a_fake_gateway_answering_after(Duration::from_millis(1000)).await
    }

    async fn a_fake_gateway_answering_after(pause: Duration) -> String {
        use axum::http::header;
        use axum::response::{IntoResponse, Response};
        use axum::routing::{get, post};
        use axum::{Json, Router};

        async fn issue() -> Json<Value> {
            Json(json!({"id": "tok-1", "token": "test-token", "task_id": "session:x", "project": "demo", "expires_at": 4_000_000_000u64}))
        }
        async fn usage(AxumPath(_id): AxumPath<String>) -> Json<Value> {
            Json(json!({"prompt_tokens": 11, "completion_tokens": 7, "cache_read_tokens": 3, "requests": 2}))
        }
        async fn revoke(AxumPath(_id): AxumPath<String>) -> &'static str {
            "revoked"
        }
        async fn chat(pause: Duration, Json(_body): Json<Value>) -> Response {
            tokio::time::sleep(pause).await;
            let frame = json!({"id": "chat", "choices": [{"delta": {"content": "the list is answering"}, "finish_reason": "stop"}]});
            ([(header::CONTENT_TYPE, "text/event-stream")], format!("data: {frame}\n\ndata: [DONE]\n\n")).into_response()
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/admin/tokens", post(issue))
            .route("/admin/tokens/{id}/usage", get(usage))
            .route("/admin/tokens/{id}", axum::routing::delete(revoke))
            .route("/v1/chat/completions", post(move |body: Json<Value>| chat(pause, body)))
            .with_state(0usize);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    async fn diff_text_of(state: Arc<ApiState>, id: &str) -> String {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let said = http.get(format!("{base}/v1/tasks/{id}/diff?repo=app")).send().await.unwrap();
        assert_eq!(said.status(), reqwest::StatusCode::OK);
        said.text().await.unwrap()
    }

    fn only_the_task_s_own_files(diff: &str) -> (usize, usize, bool) {
        let files = diff.matches("diff --git").count();
        let added = diff.lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")).count();
        (files, added, diff.contains("b/own.rs"))
    }
