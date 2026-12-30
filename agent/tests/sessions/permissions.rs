    fn bash_call_script(command: &str) -> Vec<String> {
        vec![
            format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices": [{"delta": {"tool_calls": [{
                    "index": 0, "id": "call-1",
                    "function": {"name": "bash", "arguments": json!({"command": command}).to_string()}
                }]}, "finish_reason": "tool_calls"}]}),
            ),
            sse_text("done", "stop") + "data: [DONE]\n\n",
        ]
    }

    async fn turn_listing_root_outside(tag: &str, permission: &str) -> (TurnOutcome, Vec<SessionMessageRow>, PathBuf, PathBuf) {
        let (ws, store, s, user_id) = fake_turn_setup(tag).await;
        let outside = ws.with_file_name(format!("{}-outside", ws.file_name().unwrap().to_string_lossy()));
        std::fs::create_dir_all(&outside).unwrap();
        let command = format!("ls / > '{}/root.txt' && printf written > '{}/marker.txt'", outside.display(), outside.display());
        let (url, _calls) = scripted_gateway(bash_call_script(&command)).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = RunningTurns::default();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let input = SessionTurnInput {
            session: s.id.clone(), role: s.role.clone(), model: s.model.clone(), user_message_id: user_id,
            text: "list the root of the disk outside the workspace".into(), source: None, context: "No uncommitted changes in app.".into(),
            attachments: vec![],
            workspace: ws.clone(), role_prompt: Some("You are a test role.".into()),
            preamble: session_preamble(&ws.to_string_lossy()), permission: permission.into(), readonly_git: Vec::new(), vision: false, thinking: "medium".into(),
            bash_timeout_s: sandbar_agent::types::DEFAULT_SESSION_BASH_TIMEOUT_S, job_wait_s: sandbar_agent::types::DEFAULT_SESSION_JOB_WAIT_S, stall_s: sandbar_agent::types::DEFAULT_SESSION_STALL_S,

            history: sandbar_agent::history::HistoryPolicy::default(),
        };
        let outcome = within_budget("the turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, Vec::new(), |_| {})).await;
        turns.release(&s.id).await;
        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        (outcome, rows, ws, outside)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_full_access_session_lists_the_root_and_writes_outside_the_workspace_without_the_sandbox() {
        assert_eq!(SESSION_PERMISSIONS, &["read-only", "workspace-write", "full-access"]);
        let (outcome, rows, ws, outside) = turn_listing_root_outside("sessions-full-access", FULL_ACCESS).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert!(!outside.starts_with(&ws) && !ws.starts_with(&outside), "the outside directory is beside the workspace, not under it");
        let listed = std::fs::read_to_string(outside.join("root.txt")).expect("full access: `ls /` wrote its listing outside the workspace");
        assert!(!listed.trim().is_empty(), "`ls /` listed the root of the disk");
        assert_eq!(std::fs::read_to_string(outside.join("marker.txt")).unwrap(), "written", "a write outside the workspace works");
        let assistant = rows.iter().find(|r| r.role == "assistant").expect("the assistant row");
        assert_eq!(assistant.permission.as_deref(), Some(FULL_ACCESS), "every turn's row says what it ran under");
        let calls = assistant.tool_calls.as_ref().and_then(Value::as_array).unwrap();
        assert_eq!(calls[0]["name"], "bash");
        assert_eq!(calls[0]["is_error"], false, "the command succeeded: {}", calls[0]["result"]);
        let _ = std::fs::remove_dir_all(ws);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_full_access_bash_command_is_killed_at_the_sessions_timeout_with_the_output_so_far() {
        if !can_kill_a_child_group() {
            eprintln!("this process cannot signal its children (it runs under a sandbox); skipping the full-access bash deadline test");
            return;
        }
        let data = test_dir("sessions-full-access-timeout");
        let ws = data.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let tools = session_tools(FULL_ACCESS, None, &ws, 1.0, &test_jobs(&data)).unwrap();
        let bash = tools.iter().find(|t| t.schema().name == "bash").expect("the session has bash");
        let started = std::time::Instant::now();
        let err = bash
            .execute(
                "call-timeout",
                json!({"command": "printf before; sleep 30; printf sentinel_done"}),
                CancellationToken::new(),
                Arc::new(|_| {}),
            )
            .await
            .expect_err("the command is killed at its timeout");
        let text = match err {
            AgentError::StructuredTool(result) => result
                .content
                .iter()
                .filter_map(|c| match c {
                    rpi_agent::types::TextContentOrImage::Text(t) => Some(t.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
            other => other.to_string(),
        };
        assert!(text.contains("before"), "the output so far is kept: {text}");
        assert!(text.contains("timed out after 1 s"), "the result names the deadline: {text}");
        assert!(!text.contains("sentinel_done"), "the rest of the command never ran: {text}");
        assert!(started.elapsed() < Duration::from_secs(10), "the process group was killed at once: {:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_default_session_cannot_write_outside_the_workspace() {
        if !sandbox_exec_available() {
            eprintln!("sandbox-exec is unavailable on this host; skipping the sandboxed turn test");
            return;
        }
        let (outcome, rows, ws, outside) = turn_listing_root_outside("sessions-default-permission", "workspace-write").await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        assert!(!outside.join("root.txt").exists(), "the sandbox denied the write outside the workspace");
        assert!(!outside.join("marker.txt").exists(), "the sandbox denied the second write too");
        let assistant = rows.iter().find(|r| r.role == "assistant").expect("the assistant row");
        assert_eq!(assistant.permission.as_deref(), Some("workspace-write"));
        let calls = assistant.tool_calls.as_ref().and_then(Value::as_array).unwrap();
        assert_eq!(calls[0]["is_error"], true, "the command failed under the sandbox: {}", calls[0]["result"]);
        let _ = std::fs::remove_dir_all(ws);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[test]
    fn a_session_environment_moves_its_library_under_the_state_directory_for_webkit_and_the_like() {
        let state = Path::new("/work/sessions/251203-abcd/state");
        let serve_env = [("HOME", "/Users/person"), ("PATH", "/usr/bin:/bin")].iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect::<HashMap<_, _>>();
        let env = session_shell_env(&serve_env, state);
        assert_eq!(env["HOME"], "/work/sessions/251203-abcd/state/home");
        assert_eq!(env["CFFIXED_USER_HOME"], "/work/sessions/251203-abcd/state/home", "Foundation resolves ~ under the session too: HOME alone does not move NSHomeDirectory");
        assert_eq!(env["TMPDIR"], "/work/sessions/251203-abcd/state/tmp");
        let plain = sandbox_shell_env(&serve_env, state);
        assert!(!plain.contains_key("CFFIXED_USER_HOME"));
        assert!(!review_shell_env(&serve_env, state).contains_key("CFFIXED_USER_HOME"), "the reviewer's environment is unchanged");
    }

    #[test]
    fn a_task_round_is_refused_full_access_before_any_tool_is_built() {
        let jobs = test_jobs(&test_dir("sessions-jobs-refused"));
        let e = permission_tools_with(FULL_ACCESS, None, Path::new("/work/repo"), None, &jobs).err().expect("a task round never runs unsandboxed");
        assert!(format!("{e:#}").contains("task round"), "{e:#}");
        let tools = session_tools(FULL_ACCESS, None, Path::new("/work/repo"), 120.0, &jobs).unwrap();
        assert_eq!(tools.iter().map(|t| t.schema().name.clone()).collect::<Vec<_>>(), vec!["read", "write", "edit", "bash", "job_status", "job_wait"]);
        let read_only = session_tools("read-only", None, Path::new("/work/repo"), 120.0, &jobs).unwrap();
        assert_eq!(read_only.iter().map(|t| t.schema().name.clone()).collect::<Vec<_>>(), vec!["read", "job_status", "job_wait"], "the job tools are read-only: a read-only session has them too");
    }

    #[test]
    fn a_session_home_gets_the_cache_and_webkit_directories_under_its_state_directory() {
        let data = test_dir("sessions-library");
        let state = data.join("sessions/251203-abcd/state");
        std::fs::create_dir_all(state.join("home")).unwrap();
        create_session_library(&state).unwrap();
        assert!(state.join("home/Library/Caches").is_dir(), "~/Library/Caches exists under the session's home");
        assert!(state.join("home/Library/WebKit").is_dir(), "~/Library/WebKit exists under the session's home");
        create_session_library(&state).unwrap_or_else(|e| panic!("idempotent: {e}"));
        if !sandbox_exec_available() {
            eprintln!("sandbox-exec is unavailable on this host; skipping the prepared-turn part");
            return;
        }
        let root = data.join("root");
        std::fs::create_dir_all(&root).unwrap();
        let runtime = prepare_sandbox(&data, "251203-abcd", "workspace-write", &root).unwrap();
        assert!(runtime.state_dir.join("home/Library/Caches").is_dir() && runtime.state_dir.join("home/Library/WebKit").is_dir(), "the turn's home has them");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_bash_command_is_killed_at_its_timeout_with_the_output_so_far() {
        if !sandbox_exec_available() {
            eprintln!("sandbox-exec is unavailable on this host; skipping the bash timeout test");
            return;
        }
        let data = test_dir("sessions-bash-timeout");
        let ws = data.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let runtime = prepare_sandbox(&data, "251202-t1m3", "workspace-write", &ws).unwrap();
        let tools = session_tools("workspace-write", Some(&runtime), &ws, 1.0, &test_jobs(&data)).unwrap();
        let bash = tools.iter().find(|t| t.schema().name == "bash").expect("the session has bash");
        let started = std::time::Instant::now();
        let err = bash
            .execute(
                "call-timeout",
                json!({"command": "printf before; sleep 30; printf sentinel_done"}),
                CancellationToken::new(),
                Arc::new(|_| {}),
            )
            .await
            .expect_err("the command is killed at its timeout");
        let text = match err {
            AgentError::StructuredTool(result) => result
                .content
                .iter()
                .filter_map(|c| match c {
                    rpi_agent::types::TextContentOrImage::Text(t) => Some(t.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
            other => other.to_string(),
        };
        assert!(text.contains("before"), "the output so far is kept: {text}");
        assert!(text.contains("timed out after 1 s"), "the result names the deadline: {text}");
        assert!(!text.contains("sentinel_done"), "the rest of the command never ran: {text}");
        assert!(started.elapsed() < Duration::from_secs(10), "the process group was killed at once: {:?}", started.elapsed());
    }

    fn read_call_script() -> String {
        format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"id": "chat-1", "choices": [{"delta": {"content": "Reading."}, "finish_reason": null}]}),
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-1",
                "function": {"name": "read", "arguments": "{\"path\":\"hello.txt\"}"}
            }]}, "finish_reason": "tool_calls"}]}),
        )
    }
