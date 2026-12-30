    use super::*;

    #[cfg(test)]
    mod task_tools;
    #[cfg(test)]
    mod bot_actions;
    #[cfg(test)]
    mod continues;
    #[cfg(test)]
    mod cancels;
    #[cfg(test)]
    mod fronts;
    #[cfg(test)]
    mod rebases;

    use sandbar_agent::SessionStore;

    fn canon(p: &std::path::Path) -> String {
        std::fs::canonicalize(p).map(|c| c.to_string_lossy().into_owned()).unwrap_or_else(|_| p.to_string_lossy().into_owned())
    }

    #[derive(Default)]
    struct FakeTasks;

    #[async_trait]
    impl TaskApi for FakeTasks {
        async fn open(&self, title: &str, description: &str, _workflow: Option<&str>, _repos: Vec<String>) -> Result<Value, ApiFault> {
            if title.trim().is_empty() {
                return Err(ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "task-refused", "title is required"));
            }
            if description.trim().is_empty() {
                return Err(ApiFault::new(axum::http::StatusCode::BAD_REQUEST, "task-refused", "description must not be empty for workflow quickdev"));
            }
            Ok(json!({"id": "251202-tAsk", "title": title, "state": "pending"}))
        }
        async fn list(&self, _limit: usize) -> Result<Value, ApiFault> {
            Ok(json!([{"id": "251202-tAsk", "title": "a task"}]))
        }
        async fn show(&self, id: &str) -> Result<Value, ApiFault> {
            if id == "missing" {
                return Err(ApiFault::new(axum::http::StatusCode::NOT_FOUND, "task-not-found", "task \"missing\" does not exist in project \"demo\""));
            }
            Ok(json!({"id": id, "state": "running"}))
        }
    }

    fn ctx() -> SessionToolContext {
        SessionToolContext { tasks: Arc::new(FakeTasks) }
    }

    fn call(tool: &Arc<dyn AgentTool>, args: Value) -> Result<AgentToolResult, AgentError> {
        tokio::runtime::Runtime::new().unwrap().block_on(tool.execute("call-1", args, CancellationToken::new(), Arc::new(|_| {})))
    }

    struct BotFixture {
        d: std::path::PathBuf,
        store: crate::store::Store,
        data_dir: std::path::PathBuf,
        nightwatch: SessionRow,
        watcher: SessionRow,
        person: SessionRow,
    }

    fn a_session(store: &crate::store::Store, project: &str, id: &str, kind: &str, bot: Option<&str>) -> SessionRow {
        let row = SessionRow {
            id: id.into(), project: project.into(), role: "nightwatch".into(), title: format!("{} ({project})", bot.unwrap_or("a person")),
            model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(), created_at: crate::store::now(),
            ended_at: None, agent_session: None, gateway_token_id: None, kind: kind.into(), path: None,
            bot_name: bot.map(str::to_owned), bot_goal: bot.map(|_| "watch".into()), api_token_hash: None,
            history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        };
        store.insert_session(&row).unwrap();
        row
    }

    fn bot_fixture(tag: &str) -> BotFixture {
        let d = crate::test_dir(tag);
        let ws = d.join("ws");
        let repo = ws.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(
            repo.join("sandbar.project"),
            "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[workflows.record]\ndefinition = \"builtin.land-only\"\n[roles.developer]\nagent = \"pi\"\nmodel = \"m\"\npermission = \"workspace-write\"\n",
        )
        .unwrap();
        std::fs::write(repo.join("f"), "one").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
        let data_dir = d.join("home");
        let store = crate::store::Store::open(&data_dir).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        let nightwatch = a_session(&store, "demo", "261205-nGhT", "bot", Some("nightwatch"));
        let watcher = a_session(&store, "demo", "261205-wAtc", "bot", Some("watcher"));
        let person = a_session(&store, "demo", "261205-p3rs", "chat", None);
        let task = |id: &str, project: &str, owner: Option<&str>, close: Option<&str>, workflow: &str| TaskRow {
            id: id.into(), project: project.into(), created_by: owner.unwrap_or("host").into(), owner: owner.map(str::to_owned),
            created_at: crate::store::now(), tags: json!([]), title: format!("title {id}"), desc: format!("desc {id}"),
            spec_files: json!([]), model_overrides: json!({}), workflow: workflow.into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": if workflow == crate::types::MERGE_WORKFLOW_NAME { "main".to_owned() } else { owner.map(crate::types::bot_branch).unwrap_or_else(|| "main".to_owned()) }, "base_commit": "b", "commit": null}]),
            rounds: 0, close_state: close.map(str::to_owned), modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        for t in [
            task("261205-pErS", "demo", None, None, "quickdev"),
            task("261205-pEr2", "demo", None, None, "quickdev"),
            task("261205-ownT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-othR", "demo", Some("watcher"), None, "quickdev"),
            task("261205-cloS", "demo", None, Some("completed"), "quickdev"),
            task("261205-mErG", "demo", Some("nightwatch"), None, crate::types::MERGE_WORKFLOW_NAME),
            task("261205-staT", "demo", None, None, "record"),
            task("261205-othP", "other", None, None, "quickdev"),
            task("261205-clnT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-blkT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-redT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-stpT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-cloB", "demo", Some("nightwatch"), Some("canceled"), "quickdev"),
            task("261205-runT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-rbsT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-lndT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-rndT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-agnT", "demo", Some("nightwatch"), None, "quickdev"),
            task("261205-mrG2", "demo", Some("nightwatch"), None, crate::types::MERGE_WORKFLOW_NAME),
            task("261205-mrG3", "demo", Some("nightwatch"), None, crate::types::MERGE_WORKFLOW_NAME),
            task("261205-mRgW", "demo", Some("watcher"), None, crate::types::MERGE_WORKFLOW_NAME),
            task("261205-mRgP", "demo", None, None, crate::types::MERGE_WORKFLOW_NAME),
        ] {
            store.insert_task(&t).unwrap();
        }
        let done = json!({"status": "done", "commit": "c1", "report": {}});
        let review = |blocking: usize| {
            let findings: Vec<Value> = (0..blocking).map(|i| json!({"blocking": true, "title": format!("finding {i}"), "detail": "the detail", "spec_quote": "the spec", "reproduction": "how to see it", "file": "src/lib.rs", "line": 12})).collect();
            json!({"kind": "review", "status": "done", "blocking": blocking, "non_blocking": 0, "findings": findings, "report": {}})
        };
        let finding = |title: &str| json!({"blocking": true, "title": title, "detail": "the detail", "spec_quote": "the spec", "reproduction": "how to see it", "file": "src/lib.rs", "line": 12});
        rows(&store, "261205-clnT", &[("agent", Some("done"), done.clone()), ("verify:tests:app", Some("green"), json!({"verdict": "green"})), ("review", Some("done"), review(0)), ("approval", None, Value::Null)]);
        rows(&store, "261205-blkT", &[("agent", Some("done"), done.clone()), ("verify:tests:app", Some("green"), json!({"verdict": "green"})), ("review", Some("done"), review(1)), ("approval", None, Value::Null)]);
        rows(&store, "261205-redT", &[("agent", Some("done"), done.clone()), ("verify:tests:app", Some("red"), json!({"verdict": "red", "findings": [finding("a failing test")]})), ("approval", None, Value::Null)]);
        rows(&store, "261205-stpT", &[("agent", Some("failed"), json!({"status": "failed", "commit": null, "report": {"error": "run_agent failed: the worktree is dirty"}})), ("approval", None, Value::Null)]);
        rows(&store, "261205-runT", &[("agent", None, Value::Null)]);
        rows(
            &store,
            "261205-rbsT",
            &[
                ("agent", Some("done"), done.clone()),
                ("verify:tests:app", Some("green"), json!({"verdict": "green"})),
                ("review", Some("done"), review(0)),
                ("approval", Some("approved"), json!({"decision": "approve", "actor": "nightwatch"})),
                ("rebase", Some("conflict"), json!({"outcome": "conflict", "onto": "5dbcff2fe275e64e2cc2b5b9bd000ec323133313", "conflicts": ["control/src/activities.rs"]})),
                ("approval", None, Value::Null),
            ],
        );
        {
            let conflict = store.activities_of("261205-rbsT").unwrap().into_iter().find(|a| a.kind == "rebase").unwrap();
            store.set_activity_reason(conflict.id, Some("rebase conflict on main (onto 5dbcff2): control/src/activities.rs; the worktree was restored to the approved commit f44f59c (cause: rebase)")).unwrap();
        }
        let wait_reason = |id: &str, reason: &str| {
            let open = store.activities_of(id).unwrap().into_iter().find(|a| a.kind == "approval" && a.status.is_none()).unwrap();
            store.set_activity_reason(open.id, Some(reason)).unwrap();
        };
        wait_reason("261205-blkT", "review still has blocking findings after 5 rounds\nFindings:\n- [blocking] finding 0 (src/lib.rs:12)");
        wait_reason("261205-redT", "verification still red after 5 rounds: tests: red (a failing test)");
        wait_reason("261205-rbsT", "rebase conflict on main (onto 5dbcff2): control/src/activities.rs; the worktree was restored to the approved commit f44f59c; 3 automatic resolution round(s) were tried; continue to try one more by hand, reject to stop (cause: rebase)");
        rows(
            &store,
            "261205-lndT",
            &[
                ("agent", Some("done"), done.clone()),
                ("verify:tests:app", Some("green"), json!({"verdict": "green"})),
                ("review", Some("done"), review(0)),
                ("approval", Some("approved"), json!({"decision": "approve", "actor": "nightwatch"})),
                ("rebase", Some("rebased"), json!({"outcome": "rebased", "onto": "5dbcff2fe275e64e2cc2b5b9bd000ec323133313", "old_commit": "c1", "new_commit": "c2"})),
                ("verify:tests:app", Some("red"), json!({"verdict": "red", "reds": ["cli::doctor::tests::a_tool_script_runs_after_its_write"]})),
                ("approval", None, Value::Null),
            ],
        );
        wait_reason("261205-lndT", "verification red after the rebase: tests: cli::doctor::tests::a_tool_script_runs_after_its_write");
        rows(
            &store,
            "261205-rndT",
            &[
                ("agent", Some("done"), done.clone()),
                ("verify:tests:app", Some("green"), json!({"verdict": "green"})),
                ("review", Some("done"), review(0)),
                ("approval", Some("approved"), json!({"decision": "approve", "actor": "nightwatch"})),
                ("rebase", Some("rebased"), json!({"outcome": "rebased", "onto": "5dbcff2fe275e64e2cc2b5b9bd000ec323133313", "old_commit": "c1", "new_commit": "c2"})),
                ("verify:tests:app", Some("red"), json!({"verdict": "red", "reds": ["cli::doctor::tests::a_tool_script_runs_after_its_write"]})),
                ("approval", Some("approved"), json!({"decision": "continue", "actor": "nightwatch"})),
                ("agent", Some("done"), done.clone()),
                ("verify:tests:app", Some("green"), json!({"verdict": "green"})),
                ("review", Some("done"), review(0)),
                ("rebase", Some("rebased"), json!({"outcome": "rebased", "onto": "5dbcff2fe275e64e2cc2b5b9bd000ec323133313", "old_commit": "c3", "new_commit": "c4"})),
                ("verify:tests:app", Some("red"), json!({"verdict": "red", "reds": ["cli::doctor::tests::a_tool_script_runs_after_its_write"]})),
                ("approval", None, Value::Null),
            ],
        );
        wait_reason("261205-rndT", "verification red after the rebase: tests: cli::doctor::tests::a_tool_script_runs_after_its_write");
        rows(
            &store,
            "261205-agnT",
            &[
                ("agent", Some("done"), done.clone()),
                ("verify:tests:app", Some("green"), json!({"verdict": "green"})),
                ("review", Some("done"), review(0)),
                ("approval", Some("approved"), json!({"decision": "approve", "actor": "nightwatch"})),
                ("rebase", Some("rebased"), json!({"outcome": "rebased", "onto": "5dbcff2fe275e64e2cc2b5b9bd000ec323133313", "old_commit": "c1", "new_commit": "c2"})),
                ("verify:tests:app", Some("red"), json!({"verdict": "red", "reds": ["cli::doctor::tests::a_tool_script_runs_after_its_write"]})),
                ("approval", Some("approved"), json!({"decision": "approve", "actor": "host"})),
                ("rebase", Some("up-to-date"), json!({"outcome": "up-to-date"})),
                ("verify:tests:app", Some("error"), json!({"error": "no receipt (workspace is not clean:\nM cli/doctor.rs)"})),
                ("verify:tests:app", Some("error"), json!({"error": "no receipt (workspace is not clean:\nM cli/doctor.rs)"})),
                ("approval", Some("approved"), json!({"decision": "approve", "actor": "host"})),
                ("rebase", Some("error"), json!({"repo": "app", "outcome": "error"})),
                ("rebase", Some("error"), json!({"repo": "app", "outcome": "error"})),
                ("rebase", Some("error"), json!({"repo": "app", "outcome": "error"})),
                ("approval", None, Value::Null),
            ],
        );
        wait_reason("261205-agnT", "cannot check or rebase (repository app): worktree /runs/261205-agnT/app is at d500d16c75feebbd3a060335b1174222e12c60b0, not the round's commit 822f1fe59925ff731adcd05f9cbb7c492ac6f971; not landing its tree");
        BotFixture { d, store, data_dir, nightwatch, watcher, person }
    }

    fn rows(store: &crate::store::Store, id: &str, rows: &[(&str, Option<&str>, Value)]) {
        for (kind, status, result) in rows {
            let act = store.start_activity(id, kind, Some(1)).unwrap();
            if let Some(status) = status {
                store.finish_activity(act, 0.0, status, None, None).unwrap();
            }
            if !result.is_null() {
                store.set_activity_result(act, result).unwrap();
            }
        }
    }

    #[derive(Default)]
    struct LandDouble {
        refuses: bool,
        handed: std::sync::Mutex<Vec<crate::api::NewTask>>,
    }

    impl LandDouble {
        fn made() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn refusing() -> Arc<Self> {
            Arc::new(Self { refuses: true, handed: Default::default() })
        }
        fn handed(&self) -> Vec<crate::api::NewTask> {
            self.handed.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl LandCreation for LandDouble {
        async fn create(&self, new: crate::api::NewTask) -> Result<Value, ApiFault> {
            self.handed.lock().unwrap().push(new.clone());
            if self.refuses {
                return Err(ApiFault::new(
                    axum::http::StatusCode::BAD_REQUEST,
                    "project-refused",
                    format!("project {:?} could not be opened", new.project),
                ));
            }
            Ok(json!({"id": "261205-lanD", "project": new.project, "title": new.title, "desc": new.desc, "workflow": new.workflow, "created_by": new.created_by, "owner": new.owner, "state": "pending"}))
        }
    }

    fn action_ctx(f: &BotFixture, session: &SessionRow, starter: RoundStarter, land: Arc<dyn LandCreation>) -> BotActionToolContext {
        BotActionToolContext {
            store: f.store.clone(),
            data_dir: f.data_dir.clone(),
            events: crate::events::EventLog::new(),
            session: session.clone(),
            starter,
            land,
            signing: Arc::new(SigningDouble::default()),
            continuing: ContinuingDouble::made(),
            cancelling: CancellingDouble::made(),
            fronting: FrontingDouble::made(),
            merging: MergeOpeningDouble::made(),
            resolving: MergeResolutionDouble::made(),
        }
    }

    #[derive(Default)]
    struct MergeOpeningDouble {
        opened: std::sync::Mutex<Vec<(String, String)>>,
        refuses: Option<(&'static str, String)>,
        candidate: bool,
    }

    impl MergeOpeningDouble {
        fn made() -> Arc<Self> {
            Arc::new(Self { opened: Default::default(), refuses: None, candidate: true })
        }
        fn without_candidate() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn refusing(code: &'static str, message: &str) -> Arc<Self> {
            Arc::new(Self { opened: Default::default(), refuses: Some((code, message.to_owned())), candidate: true })
        }
        fn opened(&self) -> Vec<(String, String)> {
            self.opened.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl MergeOpening for MergeOpeningDouble {
        async fn open(&self, project: &str, owner: &str, _jira: Option<String>) -> Result<Value, ApiFault> {
            self.opened.lock().unwrap().push((project.to_owned(), owner.to_owned()));
            if let Some((code, message)) = &self.refuses {
                return Err(ApiFault::new(axum::http::StatusCode::CONFLICT, code, message.clone()));
            }
            let branch = crate::types::bot_branch(owner);
            let mut view = json!({"id": "261207-mErG", "project": project, "branch": branch, "target": "main", "state": "verifying", "commit_lines": [], "fix_tasks": []});
            if self.candidate {
                view["candidate"] = json!([{"repo": "app", "source": branch, "target": "main", "commit": "0123456789abcdef"}]);
            }
            Ok(view)
        }
    }

    #[derive(Default)]
    struct MergeResolutionDouble {
        told: std::sync::Mutex<Vec<(String, crate::types::RebaseResolved)>>,
        refuses: bool,
    }

    impl MergeResolutionDouble {
        fn made() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn refusing() -> Arc<Self> {
            Arc::new(Self { told: Default::default(), refuses: true })
        }
        fn told(&self) -> Vec<(String, crate::types::RebaseResolved)> {
            self.told.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl MergeResolution for MergeResolutionDouble {
        async fn resolved(&self, ticket: &str, resolved: &crate::types::RebaseResolved) -> Result<(), ApiFault> {
            self.told.lock().unwrap().push((ticket.to_owned(), resolved.clone()));
            if self.refuses {
                return Err(ApiFault::new(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "temporal", "cannot send the signal".to_owned()));
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct ContinuingDouble {
        continued: std::sync::Mutex<Vec<(String, String)>>,
        refuses: Option<(&'static str, String)>,
        says: std::collections::BTreeMap<String, crate::types::WaitKind>,
    }

    impl ContinuingDouble {
        fn made() -> Arc<Self> {
            Arc::new(Self { says: the_runs_words(), ..Self::default() })
        }
        fn quiet() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn saying(id: &str, kind: crate::types::WaitKind) -> Arc<Self> {
            let mut says = the_runs_words();
            says.insert(id.to_owned(), kind);
            Arc::new(Self { says, ..Self::default() })
        }
        fn refusing(code: &'static str, message: &str) -> Arc<Self> {
            Arc::new(Self { says: the_runs_words(), continued: Default::default(), refuses: Some((code, message.to_owned())) })
        }
        fn continued(&self) -> Vec<(String, String)> {
            self.continued.lock().unwrap().clone()
        }
    }

    fn the_runs_words() -> std::collections::BTreeMap<String, crate::types::WaitKind> {
        [("261205-rbsT".to_owned(), crate::types::WaitKind::Rebase), ("261205-redT".to_owned(), crate::types::WaitKind::Rework), ("261205-lndT".to_owned(), crate::types::WaitKind::Approval), ("261205-rndT".to_owned(), crate::types::WaitKind::Approval), ("261205-agnT".to_owned(), crate::types::WaitKind::Approval)].into_iter().collect()
    }

    #[async_trait]
    impl TaskContinuing for ContinuingDouble {
        async fn continue_round(&self, id: &str, actor: &str) -> Result<Value, ApiFault> {
            self.continued.lock().unwrap().push((id.to_owned(), actor.to_owned()));
            if let Some((code, message)) = &self.refuses {
                return Err(ApiFault::new(axum::http::StatusCode::CONFLICT, code, message.clone()));
            }
            Ok(json!({"id": id, "state": "running", "approval": {"waiting": false, "decision": "continue", "actor": actor}, "message": crate::api::CONTINUE_IN_PROGRESS}))
        }

        async fn run_says(&self, t: &TaskRow) -> Option<crate::types::WaitKind> {
            self.says.get(&t.id).copied()
        }
    }

    #[derive(Default)]
    struct SigningDouble {
        signed: std::sync::Mutex<Vec<(String, String)>>,
    }

    impl SigningDouble {
        fn made() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn signed(&self) -> Vec<(String, String)> {
            self.signed.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl TaskSigning for SigningDouble {
        async fn approve(&self, id: &str, actor: &str) -> Result<Value, ApiFault> {
            self.signed.lock().unwrap().push((id.to_owned(), actor.to_owned()));
            Ok(json!({"id": id, "state": "awaiting_ruling", "approval": {"waiting": false, "decision": "approve", "actor": actor}}))
        }
    }

    #[derive(Default)]
    struct CancellingDouble {
        cancelled: std::sync::Mutex<Vec<(String, String, String)>>,
        refuses: Option<(&'static str, String)>,
    }

    impl CancellingDouble {
        fn made() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn refusing(code: &'static str, message: &str) -> Arc<Self> {
            Arc::new(Self { cancelled: Default::default(), refuses: Some((code, message.to_owned())) })
        }
        fn cancelled(&self) -> Vec<(String, String, String)> {
            self.cancelled.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl cancel::TaskCancelling for CancellingDouble {
        async fn cancel(&self, id: &str, actor: &str, through: &str) -> Result<Value, ApiFault> {
            self.cancelled.lock().unwrap().push((id.to_owned(), actor.to_owned(), through.to_owned()));
            if let Some((code, message)) = &self.refuses {
                return Err(ApiFault::new(axum::http::StatusCode::CONFLICT, code, message.clone()));
            }
            Ok(json!({"id": id, "state": "closed", "close_state": "canceled", "reason": format!("cancelled through {through}"), "history": "/tmp/history.md", "history_error": null}))
        }
    }

    #[derive(Default)]
    struct FrontingDouble {
        fronted: std::sync::Mutex<Vec<(String, String)>>,
        refuses: Option<(&'static str, String)>,
    }

    impl FrontingDouble {
        fn made() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn refusing(code: &'static str, message: &str) -> Arc<Self> {
            Arc::new(Self { fronted: Default::default(), refuses: Some((code, message.to_owned())) })
        }
        fn fronted(&self) -> Vec<(String, String)> {
            self.fronted.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl front::TaskFronting for FrontingDouble {
        async fn front(&self, id: &str, actor: &str) -> Result<Value, ApiFault> {
            self.fronted.lock().unwrap().push((id.to_owned(), actor.to_owned()));
            if let Some((code, message)) = &self.refuses {
                return Err(ApiFault::new(axum::http::StatusCode::CONFLICT, code, message.clone()));
            }
            Ok(json!({"id": id, "state": "queued", "slot": {"waiting": true, "place": 1, "fronted": {"by": actor}}, "front": {"activity_id": 7, "priority": 1, "place": 1, "passed": ["261205-oth1", "261205-oth2"]}}))
        }
    }

    async fn lines(f: &BotFixture, session: &SessionRow) -> Vec<String> {
        let row = f.store.session(&session.id).unwrap().unwrap();
        crate::sessions::session_messages_read(&f.store, &row).await.unwrap().into_iter().filter(|m| m.role == "system").map(|m| m.text).collect()
    }

    fn ends_with_clock(line: &str) -> bool {
        let b = line.as_bytes();
        b.len() >= 5 && b[b.len() - 3] == b':' && b[b.len() - 5..b.len()].iter().all(|c| c.is_ascii_digit() || *c == b':')
    }

    async fn call_async(tool: &Arc<dyn AgentTool>, args: Value) -> Result<AgentToolResult, AgentError> {
        tool.execute("call-1", args, CancellationToken::new(), Arc::new(|_| {})).await
    }

    fn refused_fault(r: ApiFault, status: axum::http::StatusCode, code: &str, says: &[&str]) {
        assert_eq!((r.status, r.code), (status, code), "{}", r.message);
        for said in says {
            assert!(r.message.contains(said), "{} does not say {said:?}", r.message);
        }
    }

    fn git_at(dir: &Path, args: &[&str]) -> String {
        crate::project::git(dir, args).unwrap()
    }

    fn commit_at(dir: &Path, message: &str) {
        git_at(dir, &["add", "-A"]);
        git_at(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", message]);
    }

    fn task_worktree_of(f: &BotFixture, id: &str) -> std::path::PathBuf {
        let repo = f.d.join("ws/app");
        let base = git_at(&repo, &["rev-parse", "HEAD"]);
        let worktree = crate::types::task_worktree_dir(&f.d.join("ws/.sandbar/runs").join(id), id, "app");
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        git_at(&repo, &["worktree", "add", "--detach", "-q", &worktree.to_string_lossy(), &base]);
        worktree
    }

    fn mid_rebase(f: &BotFixture, id: &str, staged: bool) -> (std::path::PathBuf, String, String) {
        mid_rebase_as(f, id, staged, None)
    }

    fn mid_rebase_as(f: &BotFixture, id: &str, staged: bool, on_branch: Option<&str>) -> (std::path::PathBuf, String, String) {
        let repo = f.d.join("ws/app");
        let base = git_at(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("f"), format!("main of {id}\n")).unwrap();
        std::fs::write(repo.join("only-main"), format!("from main of {id}\n")).unwrap();
        commit_at(&repo, "main moved");
        let tip = git_at(&repo, &["rev-parse", "HEAD"]);
        let worktree = crate::types::task_worktree_dir(&f.d.join("ws/.sandbar/runs").join(id), id, "app");
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        git_at(&repo, &["worktree", "add", "--detach", "-q", &worktree.to_string_lossy(), &base]);
        std::fs::write(worktree.join("f"), "task\n").unwrap();
        std::fs::write(worktree.join("task-only"), "the task's own\n").unwrap();
        commit_at(&worktree, "the approved commit");
        let approved = git_at(&worktree, &["rev-parse", "HEAD"]);
        if let Some(b) = on_branch {
            git_at(&worktree, &["checkout", "-q", "-b", b]);
        }
        let out = std::process::Command::new("git").args(["-C", &worktree.to_string_lossy(), "rebase", &tip]).output().unwrap();
        assert!(!out.status.success(), "the rebase stops on the conflict");
        assert_eq!(git_at(&worktree, &["diff", "--name-only", "--diff-filter=U"]).trim(), "f");
        if staged {
            std::fs::write(worktree.join("f"), "resolved: both sides\n").unwrap();
            git_at(&worktree, &["add", "f"]);
        }
        (worktree, tip, approved)
    }

    fn refused_fault_because(r: ApiFault, status: axum::http::StatusCode, code: &str, says: &[&str], because: &str) {
        assert_eq!((r.status, r.code), (status, code), "{because}: {}", r.message);
        for said in says {
            assert!(r.message.contains(said), "{because}: the refusal does not say {said:?}: {}", r.message);
        }
    }

    fn a_merge_ticket(f: &BotFixture, id: &str, owner: &str, source: Option<&str>) -> TaskRow {
        let row = TaskRow {
            id: id.into(), project: "demo".into(), created_by: owner.into(), owner: Some(owner.into()), created_at: crate::store::now(),
            tags: json!(["merge"]), title: format!("merge bot/{owner}"), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: crate::types::MERGE_WORKFLOW_NAME.into(), workflow_id: Some(format!("task-{id}")),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": source}]),
            rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        f.store.insert_task(&row).unwrap();
        row
    }

    fn mid_rebase_ticket(f: &BotFixture, id: &str, owner: &str, source: Option<&str>, on_branch: Option<&str>) -> (std::path::PathBuf, String, String) {
        let (worktree, tip, approved) = mid_rebase_as(f, id, true, on_branch);
        a_merge_ticket(f, id, owner, source);
        f.store
            .set_worktrees(id, &[json!({"repo": "app", "branch": "main", "base_commit": tip, "commit": null, "merge_source": source, "rebase_from": approved, "rebase_stopped_at": git_at(&worktree, &["rev-parse", "HEAD"])})])
            .unwrap();
        (worktree, tip, approved)
    }

    fn bot_branch_ahead(f: &BotFixture, bot: &str, file: &str) -> String {
        let repo = f.d.join("ws/app");
        let branch = crate::types::bot_branch(bot);
        if crate::activities::rebase::branch_exists(&repo, &branch).unwrap() {
            git_at(&repo, &["checkout", "-q", &branch]);
        } else {
            git_at(&repo, &["checkout", "-q", "-b", &branch]);
        }
        std::fs::write(repo.join(file), "the bot's work\n").unwrap();
        commit_at(&repo, &format!("ticket 261206-abcD: {bot}'s work"));
        let tip = git_at(&repo, &["rev-parse", "HEAD"]);
        git_at(&repo, &["checkout", "-q", "main"]);
        assert!(!repo.join(file).exists(), "the bot's work is on its branch only; main is as it was");
        tip
    }

    fn mid_rebase_twice(f: &BotFixture, id: &str) -> (std::path::PathBuf, String, String) {
        let repo = f.d.join("ws/app");
        let worktree = task_worktree_of(f, id);
        std::fs::write(worktree.join("f"), "task one\n").unwrap();
        commit_at(&worktree, "the first commit");
        std::fs::write(worktree.join("k"), "task k\n").unwrap();
        commit_at(&worktree, "the second commit");
        let approved = git_at(&worktree, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("f"), "main\n").unwrap();
        std::fs::write(repo.join("k"), "main k\n").unwrap();
        commit_at(&repo, "main moved");
        let tip = git_at(&repo, &["rev-parse", "HEAD"]);
        let out = std::process::Command::new("git").args(["-C", &worktree.to_string_lossy(), "rebase", &tip]).output().unwrap();
        assert!(!out.status.success(), "the rebase stops on the first conflict");
        assert_eq!(git_at(&worktree, &["diff", "--name-only", "--diff-filter=U"]).trim(), "f");
        std::fs::write(worktree.join("f"), "resolved one\n").unwrap();
        git_at(&worktree, &["add", "f"]);
        (worktree, tip, approved)
    }

    async fn a_subscription_state(f: &BotFixture) -> Arc<ApiState> {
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

    async fn call_as_the_loop_does(tool: &Arc<dyn AgentTool>, args: Value) -> Result<AgentToolResult, String> {
        let prepared = tool.prepare_arguments(args).map_err(|e| e.to_string())?;
        let call = rpi_ai::types::ToolCall { kind: Default::default(), id: "call-1".into(), name: tool.schema().name.clone(), arguments: prepared, thought_signature: None, namespace: None, recorded: None };
        let validated = rpi_ai::validate_tool_arguments(tool.schema(), &call).map_err(|e| e.to_string())?;
        tool.execute("call-1", validated, CancellationToken::new(), Arc::new(|_| {})).await.map_err(|e| e.to_string())
    }

    #[tokio::test]
    async fn a_bot_subscribes_its_own_session_through_the_argument_schema_the_loop_validates() {
        let f = bot_fixture("session-tools-subscribe");
        let state = a_subscription_state(&f).await;
        let tools = subscription_tools(SubscriptionToolContext::control(state, f.nightwatch.clone()));
        assert_eq!(tools.iter().map(|t| t.label()).collect::<Vec<_>>(), vec!["subscribe", "list_subscriptions", "unsubscribe"]);
        for event in ["waiting", "verification_red", "landed"] {
            let made = call_as_the_loop_does(&tools[0], json!({"source": "task", "condition": {"event": event, "owned_only": true}, "prompt": format!("a task of mine: {event}")})).await.unwrap();
            assert_eq!(made.details["session"].as_str(), Some(f.nightwatch.id.as_str()), "{event}: the bot's own session");
            assert_eq!(made.details["created_by"], json!("nightwatch"), "{event}: the bot is its creator");
            assert_eq!(made.details["condition"]["event"], json!(event), "{event}");
        }
        let made = call_as_the_loop_does(&tools[0], json!({"source": "time", "condition": {"mode": "interval", "seconds": 600}, "prompt": "tick"})).await.unwrap();
        assert_eq!(made.details["condition_summary"], json!("every 600 s"));
        assert_eq!(made.details["session"].as_str(), Some(f.nightwatch.id.as_str()));
        assert_eq!(made.details["created_by"], json!("nightwatch"));
        let quoted = call_as_the_loop_does(&tools[0], json!({"source": "time", "condition": {"mode": "interval", "seconds": "600"}, "prompt": "tick"})).await.unwrap();
        assert_eq!(quoted.details["condition_summary"], json!("every 600 s"), "the number a model writes as a string is the same subscription");
        assert_eq!(quoted.details["condition"]["seconds"], json!(600), "the server is handed a number: {}", quoted.details["condition"]);
        assert_eq!(quoted.details["created_by"], json!("nightwatch"));
        let daily = call_as_the_loop_does(&tools[0], json!({"source": "time", "condition": {"mode": "daily", "hour": "3", "minute": "0"}, "prompt": "nightly"})).await.unwrap();
        assert_eq!(daily.details["condition_summary"], json!("daily at 03:00 local"));
        let float = call_as_the_loop_does(&tools[0], json!({"source": "time", "condition": {"mode": "interval", "seconds": 600.0}, "prompt": "tick"})).await.unwrap();
        assert_eq!(float.details["condition_summary"], json!("every 600 s"), "a whole number written as a float is the same subscription");
        let refused = call_as_the_loop_does(&tools[0], json!({"source": "time", "condition": {"mode": "interval", "seconds": 600.5}, "prompt": "tick"})).await.unwrap_err();
        assert!(refused.contains("`seconds` must be a whole number"), "{refused}");
        let rows = f.store.subscriptions_of(&f.nightwatch.id).unwrap();
        assert_eq!(rows.len(), 7, "three task events, three intervals and a daily, each a row of the bot's own session");
        assert!(rows.iter().all(|r| r.session_id == f.nightwatch.id && r.created_by == "nightwatch"), "{rows:?}");
        assert_eq!(f.store.subscriptions_of(&f.watcher.id).unwrap().len(), 0, "another bot's session has none");
        let _ = std::fs::remove_dir_all(&f.d);
    }
