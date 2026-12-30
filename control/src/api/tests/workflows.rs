    use super::*;

    #[tokio::test]
    async fn get_projects_lists_the_registered_projects() {
        let store = Store::open(&crate::test_dir("api-projects")).unwrap();
        store.blocking().upsert_project("beta", "/workspaces/beta").await.unwrap();
        store.blocking().upsert_project("alpha", "/workspaces/alpha").await.unwrap();

        let r = list_projects_response(&store).await;
        assert_eq!(r.status(), StatusCode::OK);
        let v = response_json(r).await;
        let rows = v.as_array().expect("GET /v1/projects returns an array");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], "alpha");
        assert_eq!(rows[0]["workspace"], "/workspaces/alpha");
        for row in rows {
            let fields: BTreeSet<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(fields, BTreeSet::from(["id", "workspace", "created_at", "last_opened_at"]));
            assert!(row["created_at"].as_str().is_some_and(|s| !s.is_empty()));
            assert!(row["last_opened_at"].as_str().is_some_and(|s| !s.is_empty()));
        }
    }

    #[tokio::test]
    async fn a_quickdev_task_without_a_description_is_refused() {
        let r = empty_desc_refusal("builtin.quickdev", "  ").expect("quickdev needs a description");
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        assert_eq!(r.code, "task-refused");
        assert_eq!(r.message, "description must not be empty for workflow quickdev");

        assert!(empty_desc_refusal("builtin.quickdev", "do the thing").is_none());
        assert!(empty_desc_refusal("builtin.land-only", "").is_none(), "a land-only task may have an empty description");
    }

    #[tokio::test]
    async fn a_land_only_task_is_not_refused_for_a_running_turn_while_a_merge_ticket_still_is() {
        let loaded = three_workflows();
        let wf = |k: &str| loaded.project.workflows.get(k).cloned().unwrap_or_else(|| panic!("the project declares {k}"));
        let running = crate::sessions::RunningTurns::default();
        running.claim("261205-abcd", "demo").await.expect("precondition: the session is free");
        assert_eq!(running.busy_of("demo").await, vec!["261205-abcd".to_owned()], "precondition: the turn runs");
        assert!(creation_refusal(&loaded, "record", &wf("record"), None, "").is_none(), "a land-only task is opened while the turn runs; its land step waits for it");
        assert!(creation_refusal(&loaded, "record", &wf("record"), None, "Land the doc fix").is_none());
        assert!(creation_refusal(&loaded, "quickdev", &wf("quickdev"), None, "do it").is_none(), "an ordinary task is not refused for a running turn either");

        let r = creation_refusal(&loaded, "merge", &wf("merge"), None, "merge it").expect("a merge ticket is not an ordinary task");
        assert_eq!((r.status, r.code), (StatusCode::BAD_REQUEST, "task-refused"));
        for words in ["merge ticket", "bot's branch", "fast-forwards the project branch", "sandbar merge new --project demo --owner <bot>"] {
            assert!(r.message.contains(words), "{words:?} is missing from: {}", r.message);
        }

        assert!(creation_refusal(&loaded, "record", &wf("record"), Some("nightwatch"), "").is_none(), "a bot's own land-only task lands on bot/nightwatch, not on the project's branch, so opening it is not refused; a person's task handed to a bot is");

        assert!(creation_refusal(&loaded, "quickdev", &wf("quickdev"), None, " ").is_some_and(|r| r.message.contains("description")));
        running.release("261205-abcd").await;
    }

    #[test]
    fn the_land_step_s_wait_is_the_task_s_current_step_while_it_waits() {
        let wf = Some(json!({"state": "running", "detail": "land-only: repository app"}));
        let waiting = "waiting for the running turn to end (1 m 20 s): session 261205-abcd";
        let open = |kind: &str, reason: Option<&str>| crate::store::ActivityRow {
            id: 9, task_id: "t".into(), kind: kind.into(), round: Some(1), started_at: String::new(), elapsed_s: None, tokens: None, turns: None,
            status: None, result: None, attempts: None, reason: reason.map(str::to_owned), attempt: Some(1),
        };
        assert_eq!(land_wait_step(&[open("land", Some(waiting))]).as_deref(), Some(waiting));
        assert_eq!(task_detail(wf.as_ref(), &[open("land", Some(waiting))]).as_deref(), Some(waiting), "the wait replaces the workflow's words");
        assert_eq!(task_detail(None, &[open("land", Some(waiting))]).as_deref(), Some(waiting), "and stands alone when Temporal cannot answer");
        let mut ended = open("land", Some(waiting));
        ended.status = Some("skipped".into());
        assert_eq!(land_wait_step(&[ended.clone()]), None, "a refusal on a closed row is not progress");
        ended.status = Some("green".into());
        assert_eq!(land_wait_step(&[ended]), None, "a landed row is not a wait");
        assert_eq!(land_wait_step(&[open("land", None)]), None);
        assert_eq!(land_wait_step(&[open("land", Some("  "))]), None);
        assert_eq!(land_wait_step(&[open("approval", Some(waiting))]), None, "another step's row");
        assert_eq!(land_wait_step(&[]), None);
        assert_eq!(task_detail(wf.as_ref(), &[open("approval", None)]).as_deref(), Some("land-only: repository app"), "the workflow's words otherwise");
        assert_eq!(task_detail(None, &[]), None);
        let t = task_row("t");
        let row = session_task_row(&t, "running", wf.as_ref(), &[open("land", Some(waiting))]);
        assert_eq!(row["detail"], waiting);
        let view = session_task_view(&t, "running", wf.as_ref(), &[open("land", Some(waiting))]);
        assert_eq!(view["detail"], waiting);
    }

    #[test]
    fn a_bot_s_session_row_keeps_the_wait_word_and_the_step_s_wait_together() {
        let mut t = task_row("261205-botT");
        t.owner = Some("nightwatch".into());
        let acts = clean_review_rows(1);
        let wf = Some(json!({"state": "awaiting_ruling", "waiting_approval": true, "waiting_for": null, "detail": "the review is clean; the landing waits"}));
        for (what, built) in [
            ("the row", session_task_row(&t, "awaiting_ruling", wf.as_ref(), &acts)),
            ("the view", session_task_view(&t, "awaiting_ruling", wf.as_ref(), &acts)),
        ] {
            assert_eq!(built["waiting_for"], "approval", "{what} says what the wait is for: {built}");
            assert_eq!(built["detail"], "the review is clean; the landing waits", "{what} keeps the workflow's words: {built}");
        }
        let mut rows = acts.clone();
        rows.push(decided(5, "approve"));
        let mut land = row(6, "land", None, Value::Null);
        land.reason = Some("waiting for the running turn to end (1 m 20 s): session 261205-abcd".into());
        rows.push(land);
        let built = session_task_row(&t, "running", None, &rows);
        assert_eq!(built["detail"], "waiting for the running turn to end (1 m 20 s): session 261205-abcd", "the land step's own wait is the detail: {built}");
        assert!(built["waiting_for"].is_null(), "and the wait word is still there, saying no decision waits: {built}");
        let built = session_task_view(&t, "running", None, &rows);
        assert_eq!(built["detail"], "waiting for the running turn to end (1 m 20 s): session 261205-abcd", "the view reads the land step's wait too: {built}");
        assert!(built["waiting_for"].is_null(), "the view's wait word survives main's detail: {built}");
    }

    #[tokio::test]
    async fn back_to_back_tasks_on_one_repository_get_distinct_worktree_names_and_leave_no_stale_entry() {
        let d = crate::test_dir("api-worktree-names");
        let ws = d.join("ws");
        let repo_dir = ws.join("app");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let g = |args: &[&str]| crate::project::git(&repo_dir, args).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("f"), "one").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let head = g(&["rev-parse", "HEAD"]);
        let runs = ws.join(".sandbar/runs");
        let loaded = LoadedProject {
            name: "demo".into(),
            workspace: ws.to_string_lossy().into_owned(),
            file: String::new(),
            repo: "app".into(),
            commit: head.clone(),
            branch: "main".into(),
            file_text: String::new(), declaration: String::new(),
            overrides: Vec::new(),
            project: crate::project::ProjectFile {
                version: 1,
                name: "demo".into(),
                repositories: vec![crate::project::Repository { id: "app".into(), branch: "main".into(), mode: "fast-forward".into() }],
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
        };
        let store = Store::open(&d.join("home")).unwrap();
        let ctx = crate::activities::Ctx {
            store: store.clone(),
            events: EventLog::new(),
            gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"),
            gateway_proxy: String::new(),
            data_dir: d.join("home"),
        };
        let history_dir = ws.join(".sandbar/history");
        let mut names = Vec::new();
        for task in ["261130-aaaa", "261130-bbbb"] {
            let (made, _) = create_worktrees(&loaded, &ws, &runs, task, None, &loaded.project.repositories, None).unwrap();
            let wt = PathBuf::from(&made[0].worktree);
            let name = wt.file_name().unwrap().to_string_lossy().into_owned();
            assert_eq!(wt.parent(), Some(runs.join(task).as_path()), "the worktree is under its task's run directory");
            assert_eq!(name, format!("{task}-app"));
            names.push(name);

            let run_dir = runs.join(task).join("run");
            std::fs::create_dir_all(&run_dir).unwrap();
            store.insert_task(&TaskRow {
                id: task.into(),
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
                workflow_id: None,
                worktrees: json!([{"repo": "app", "branch": "main", "base_commit": head, "commit": null}]),
                rounds: 0,
                close_state: None,
                modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
            let closed = crate::activities::perform_close(&ctx, crate::types::CloseIn {
                task: task.into(),
                project: "demo".into(),
                workspace: String::new(),
                title: "t".into(),
                desc: "d".into(),
                spec_files: Vec::new(),
                close_state: "canceled".into(),
                reason: Some("test close".into()),
                landed: Vec::new(),
                history: json!({"kind": "local", "dir": history_dir.to_string_lossy(), "run_dir": run_dir.to_string_lossy()}),
                token_ids: Vec::new(),
                rounds: 0,
                no_checks: false,
                actor: None,
                review_note: None,
            }).await.unwrap();
            assert_eq!(closed.close_state, "canceled");
            assert!(!wt.exists(), "close removed the worktree directory");

            let list = g(&["worktree", "list", "--porcelain"]);
            let entries: Vec<&str> = list.lines().filter(|l| l.starts_with("worktree ")).collect();
            assert_eq!(entries.len(), 1, "only the main checkout is registered after the close: {list}");
            assert!(entries[0].ends_with("/app"), "the remaining entry is the main checkout: {}", entries[0]);
            assert!(!list.contains(task), "no stale entry for {task}: {list}");
        }
        assert_ne!(names[0], names[1], "two tasks on one repository get different worktree names");
        let list = g(&["worktree", "list"]);
        assert_eq!(list.lines().count(), 1, "no stale worktree entry afterwards: {list}");
        let _ = std::fs::remove_dir_all(d);
    }
