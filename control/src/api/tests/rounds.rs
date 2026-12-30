    use super::*;

    #[tokio::test]
    async fn the_task_view_carries_the_open_round_from_its_transcript_and_its_worktree() {
        let f = round_fixture("api-live-round");
        std::fs::write(f.wt.join("f"), "one\ntwo\n").unwrap();
        std::fs::write(f.wt.join("g.rs"), "fn g(){}\n").unwrap();
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        let data_dir = &f.ctx.data_dir;

        assert!(live_round(&f.store, data_dir, &t).is_none());

        let act = f.store.blocking().start_activity(&f.task, "agent", Some(1)).await.unwrap();
        let live = live_round(&f.store, data_dir, &t).expect("a round is open");
        assert_eq!((live.kind.as_str(), live.round, live.activity_id), ("agent", 1, act));
        assert_eq!((live.step.number, live.step.phase.as_str(), live.model_calls, live.tool_calls), (1, "thinking", 0, 0));
        assert!((0.0..30.0).contains(&live.elapsed_s), "counted from the row's start: {}", live.elapsed_s);
        assert_eq!(live.tokens, crate::live::LiveTokens::default());
        assert_eq!(live.files.len(), 1, "the one worktree: {:?}", live.files);
        let said: Vec<(&str, &str, Option<u64>, Option<u64>)> = live.files[0].files.iter().map(|x| (x.status.as_str(), x.path.as_str(), x.additions, x.deletions)).collect();
        assert_eq!(said, [("modified", "f", Some(2), Some(1)), ("added", "g.rs", Some(1), Some(0))]);
        assert_eq!((live.files[0].additions, live.files[0].deletions), (3, 1));
        let stages: Vec<(&str, &str)> = live.timeline.iter().map(|s| (s.id, s.status)).collect();
        assert_eq!(stages, [("worked", "current"), ("checks", "pending"), ("review", "pending"), ("approval", "pending"), ("land", "pending"), ("history", "pending")]);

        let transcript = sandbar_agent::transcript::task_round_transcript_path(data_dir, &f.task, "agent", 1);
        assert_eq!(transcript, data_dir.join("sessions/tasks/2026/12").join(&f.task).join("agent-1.jsonl"), "the file the round's writer owns, where it writes it");
        let at = chrono::Utc::now().timestamp_millis() - 4_000;
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        let mut text = transcript_with_a_tool_running(at).join("\n");
        text.push('\n');
        std::fs::write(&transcript, text).unwrap();
        let live = live_round(&f.store, data_dir, &t).expect("the round is still open");
        assert_eq!((live.model_calls, live.tool_calls), (1, 1));
        assert_eq!(live.model.as_deref(), Some("glm-5.4"));
        assert_eq!(live.tokens, crate::live::LiveTokens { input: 1_064, output: 50, cached: 64 }, "the whole prompt the model read, as the gateway accounts it");
        assert_eq!((live.step.number, live.step.phase.as_str()), (1, "tool"));
        assert!((3.9..30.0).contains(&live.step.for_s), "since the tool call started: {}", live.step.for_s);
        let tool = live.step.tool.as_ref().expect("the running tool call");
        assert_eq!((tool.name.as_str(), tool.path.as_deref()), ("edit", Some("g.rs")));

        f.store.blocking().finish_activity(act, 10.0, "done", None, None).await.unwrap();
        assert!(live_round(&f.store, data_dir, &t).is_none());
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_task_view_lists_worktree_files_once_and_not_again_under_live() {
        let f = round_fixture("api-live-no-dup-files");
        std::fs::write(f.wt.join("g.rs"), "fn g(){}\n").unwrap();
        f.store.blocking().start_activity(&f.task, "agent", Some(1)).await.unwrap();
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let detail = response_json(get_task(State(state.clone()), AxumPath(f.task.clone())).await).await;
        assert_eq!(detail["worktree"][0]["files"].as_array().map(|a| a.len()), Some(1), "{detail}");
        assert_eq!(detail["worktree"][0]["total_files"], json!(1));
        assert_eq!(detail["worktree"][0]["truncated"], json!(false));
        assert!(detail["live"].is_object(), "the open round is still on the view: {detail}");
        assert!(detail["live"].get("files").is_none(), "live does not repeat the worktree file list: {}", detail["live"]);

        let list = response_json(list_tasks(State(state), Query(ListQuery { project: Some("demo".into()), state: None, tags: None, limit: Some(100) })).await).await;
        let row = list.as_array().unwrap().iter().find(|r| r["id"] == json!(f.task)).expect("the task is in the list");
        assert!(row.get("worktree").is_none_or(Value::is_null));
        assert!(row["live"].is_object() && row["live"].get("files").is_none(), "list rows carry live progress without its file lists: {row}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_task_whose_last_row_is_a_verification_carries_its_worktrees_changes() {
        let f = round_fixture("api-worktree-verifying");
        std::fs::write(f.wt.join("f"), "one\ntwo\n").unwrap();
        std::fs::write(f.wt.join("g.rs"), "fn g(){}\n").unwrap();
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        let data_dir = &f.ctx.data_dir;
        let act = f.store.blocking().start_activity(&f.task, "agent", Some(1)).await.unwrap();
        f.store.blocking().finish_activity(act, 10.0, "done", None, None).await.unwrap();
        f.store.blocking().start_activity(&f.task, "verify:control-tests", Some(1)).await.unwrap();

        assert!(live_round(&f.store, data_dir, &t).is_none(), "a verification is not a round: the view carries none");
        let state = worktree_state(&f.store, &t, true).expect("the task's worktrees are read");
        assert_eq!(state.len(), 1, "{state:?}");
        let said: Vec<(&str, &str, Option<u64>, Option<u64>)> = state[0].files.iter().map(|x| (x.status.as_str(), x.path.as_str(), x.additions, x.deletions)).collect();
        assert_eq!(said, [("modified", "f", Some(2), Some(1)), ("added", "g.rs", Some(1), Some(0))]);
        assert!(!state[0].head.is_empty(), "the commit the worktree stands on");

        let acts = f.store.activities_of(&f.task).unwrap();
        let loaded = load_project(&f.store, "demo");
        let view = row_view(&t, "verifying", None, None, &acts, loaded.as_ref(), None, Some(&state), true).view;
        assert!(view.get("live").is_none(), "no round is open: {}", view["live"]);
        assert_eq!(view["worktree"][0]["repo"], json!("app"));
        assert_eq!(view["worktree"][0]["files"][0]["path"], json!("f"));
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_worktree_that_committed_past_the_candidate_is_said_to_have_moved_on() {
        let f = round_fixture("api-worktree-moved-on");
        let g = |a: &[&str]| crate::project::git(&f.wt, a).unwrap();
        std::fs::write(f.wt.join("g.rs"), "fn g(){}\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "the round's work"]);
        let checked = g(&["rev-parse", "HEAD"]);
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        let base = t.worktrees[0]["base_commit"].as_str().unwrap().to_owned();
        let agent = f.store.blocking().start_activity(&f.task, "agent", Some(1)).await.unwrap();
        f.store.blocking().finish_activity(agent, 10.0, "done", None, None).await.unwrap();
        let verify = f.store.blocking().start_activity(&f.task, "verify:control-tests", Some(1)).await.unwrap();
        f.store.blocking().finish_activity(verify, 1.0, "green", None, None).await.unwrap();
        f.store.blocking().set_activity_result(verify, &json!({"verdict": "green", "item": "control-tests", "repo": "app", "base": base, "range": format!("{base}..{checked}"), "builtin": false})).await.unwrap();

        let pane = |state: &str| -> sandbar_ui_core::model::Task {
            let acts = f.store.activities_of(&f.task).unwrap();
            let loaded = load_project(&f.store, "demo");
            let worktree = worktree_state(&f.store, &t, true).expect("the task's worktrees are read");
            let view = row_view(&t, state, None, None, &acts, loaded.as_ref(), None, Some(worktree.as_slice()), true).view;
            serde_json::from_value(view).unwrap()
        };

        let at_checks = pane("verifying");
        assert_eq!(sandbar_ui_core::taskpane::changes_shown(&at_checks), sandbar_ui_core::taskpane::ChangesShown::Candidate, "a clean worktree shows the candidate the checks ran on");
        assert_eq!(at_checks.checked_commits.as_ref().and_then(|c| c.get("app")).map(String::as_str), Some(checked.as_str()), "the ledger's verification row names the commit the checks ran on");
        assert!(!sandbar_ui_core::taskpane::candidate_moved_on(&at_checks), "the worktree stands on the commit the checks ran on");

        std::fs::write(f.wt.join("h.rs"), "fn h(){}\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "committed outside a round"]);
        let later = pane("awaiting_ruling");
        assert_eq!(sandbar_ui_core::taskpane::changes_shown(&later), sandbar_ui_core::taskpane::ChangesShown::Candidate);
        assert_eq!(later.worktree.as_ref().map(|w| w[0].head.clone()), Some(g(&["rev-parse", "HEAD"])), "the worktree stands on the later commit");
        assert_eq!(sandbar_ui_core::taskpane::candidate_changes(&later)[0].commit, g(&["rev-parse", "HEAD"]), "the candidate is read at the worktree's head, which is why the ledger's commit is what says it moved on");
        assert!(sandbar_ui_core::taskpane::candidate_moved_on(&later), "the pane says the worktree moved on since the checks ran");

        f.store.blocking().start_activity(&f.task, "verify:control-tests", Some(1)).await.unwrap();
        let running = pane("verifying");
        assert!(running.checked_commits.as_ref().is_none_or(|c| c.is_empty()), "a check that is still running has recorded no commit: {:?}", running.checked_commits);
        assert!(!sandbar_ui_core::taskpane::candidate_moved_on(&running), "and nothing is said about a commit no row recorded");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn the_history_location_joins_the_path_to_the_repository_it_names() {
        let f = round_fixture("api-history-relative");
        std::fs::write(
            f.repo.join("sandbar.project"),
            "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[history_as_knowledge]\nrepo = \"app\"\npath = \"history\"\n",
        ).unwrap();
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        let (history, no_checks) = history_for_task(&f.ctx, &t).await.unwrap();
        assert!(!no_checks);
        assert_eq!(history["kind"], "knowledge");
        assert_eq!(history["repo"], json!("app"), "the repository the history lives in, for a bot's branch commit");
        let repo_dir = std::fs::canonicalize(&f.repo).unwrap();
        assert_eq!(history["repo_dir"], json!(repo_dir.to_string_lossy()));
        assert_eq!(history["sub_dir"], json!(repo_dir.join("history").to_string_lossy()), "path is relative to the repository, not the workspace root");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_stop_during_a_round_leaves_the_task_open_with_the_person_reason_and_keeps_the_work() {
        let f = round_fixture("api-stop-round");
        std::fs::write(f.wt.join("f"), "two, not committed yet").unwrap();
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        let marker = stop_round(&f.ctx, &t, "running", Some(&round_running())).await.expect("a live round is stopped");
        assert_eq!(std::fs::canonicalize(&marker).unwrap(), std::fs::canonicalize(f.run_dir.join("stop")).unwrap(), "the marker the round polls");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "stopped by a person", "the round reads its reason from the marker");
        let events = f.ctx.events.after(0);
        assert!(events.iter().any(|e| e.change["state"] == "stop-requested" && e.change["reason"] == "stopped by a person"), "the stop is on the event stream: {events:?}");

        let after = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        assert_eq!(after.close_state, None, "a stop does not close the task");
        assert!(f.store.blocking().last_activity_of_kind(&f.task, "close").await.unwrap().is_none(), "a stop writes no close row");
        assert!(!f.d.join("ws/.sandbar/history").exists(), "a stop writes no history");

        assert!(f.wt.exists(), "a stop removes no worktree");
        assert_eq!(std::fs::read_to_string(f.wt.join("f")).unwrap(), "two, not committed yet", "the round's work stays where it was");
        assert_eq!(branch_tip(&f), None, "a stop keeps the work in the worktree, not on a new branch");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_cancel_during_a_round_closes_canceled_with_history_and_the_branch() {
        let f = round_fixture("api-cancel-round");
        std::fs::write(f.wt.join("f"), "two").unwrap();
        let g = |a: &[&str]| crate::project::git(&f.wt, a).unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
        let agent_commit = g(&["rev-parse", "HEAD"]);
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();

        assert!(stop_round_for_cancel(&f.ctx, &t, "running", Some(&round_running())).await.is_none(), "a cancel is never answered with the stop");
        assert!(f.run_dir.join("stop").exists(), "the round is asked to stop");
        assert!(stop_round_for_cancel(&f.ctx, &t, "awaiting_ruling", Some(&json!({"state": "awaiting_ruling", "waiting_approval": true, "round_active": false}))).await.is_none(), "a cancel outside a round is not refused");
        let (history, no_checks) = history_for_task(&f.ctx, &t).await.unwrap();
        let reason = format!("cancelled through POST /v1/tasks/{}/cancel", f.task);
        let closed = crate::activities::perform_close(&f.ctx, close_input_of(&t, "canceled", Some(reason.clone()), history, no_checks, Some("cli".into()))).await.unwrap();
        assert_eq!(closed.close_state, "canceled", "a cancel during a round closes canceled: {:?}", closed.reason);
        assert_eq!(closed.reason.as_deref(), Some(reason.as_str()));

        assert!(!closed.history_path.is_empty(), "the cancel writes the task's history");
        let md = std::fs::read_to_string(&closed.history_path).unwrap();
        assert!(md.contains("- close_state: **canceled**"), "{md}");
        assert!(md.contains(&format!("- canceled because: {reason}")), "{md}");
        assert!(md.contains(&format!("- Work kept on branch sandbar/{} in app at {agent_commit}", f.task)), "{md}");

        assert_eq!(branch_tip(&f).as_deref(), Some(agent_commit.as_str()), "the round's commit is kept on sandbar/<task>");
        assert!(!f.wt.exists(), "the worktree is removed after the work is kept");
        let after = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        assert_eq!(after.close_state.as_deref(), Some("canceled"));

        let second = open_task_or_refusal(&f.store, &f.task).err().expect("a second cancel is refused");
        assert_eq!(second.status, StatusCode::CONFLICT);
        assert_eq!(second.code, "task-closed");
        assert!(second.message.contains("already closed"), "the refusal says the task is already closed: {}", second.message);
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_cancel_after_the_landing_branch_moved_is_closed_completed_with_the_note() {
        let f = round_fixture("api-cancel-landed");
        std::fs::write(f.wt.join("f"), "two").unwrap();
        let g = |d: &Path, a: &[&str]| crate::project::git(d, a).unwrap();
        g(&f.wt, &["add", "-A"]);
        g(&f.wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
        let agent_commit = g(&f.wt, &["rev-parse", "HEAD"]);
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        let base = t.worktrees[0]["base_commit"].as_str().unwrap().to_owned();
        g(&f.repo, &["update-ref", "refs/heads/main", &agent_commit, &base]);
        let ws = f.repo.parent().unwrap();
        assert_eq!(landed_changes(&t, ws, &f.run_dir).map(|l| l[0].1.clone()).as_deref(), Some(agent_commit.as_str()), "the branch carries the task's commit");
        let (history, no_checks) = history_for_task(&f.ctx, &t).await.unwrap();
        let out = close_after_cancel(&f.ctx, &t, ws, history, no_checks, "cli", format!("cancelled through POST /v1/tasks/{}/cancel", f.task)).await.unwrap();
        assert_eq!(out.close_state, "completed", "a cancel after the landing moved main is not recorded canceled");
        assert_eq!(out.reason.as_deref(), Some(CANCEL_AFTER_LANDING_NOTE));
        let md = std::fs::read_to_string(&out.history_path).unwrap();
        assert!(md.contains("- close_state: **completed**"), "{md}");
        assert!(md.contains(CANCEL_AFTER_LANDING_NOTE), "the history carries the note: {md}");
        let after = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        assert_eq!(after.close_state.as_deref(), Some("completed"));
        assert_eq!(after.worktrees[0]["commit"].as_str(), Some(agent_commit.as_str()), "the landed commit is on the task row");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_cancel_before_any_landing_closes_canceled_as_today() {
        let f = round_fixture("api-cancel-not-landed");
        std::fs::write(f.wt.join("f"), "two").unwrap();
        let g = |a: &[&str]| crate::project::git(&f.wt, a).unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
        let agent_commit = g(&["rev-parse", "HEAD"]);
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        let ws = f.repo.parent().unwrap();
        assert_eq!(landed_changes(&t, ws, &f.run_dir), None, "the worktree changed but main did not move");
        let (history, no_checks) = history_for_task(&f.ctx, &t).await.unwrap();
        let reason = format!("cancelled through POST /v1/tasks/{}/cancel", f.task);
        let out = close_after_cancel(&f.ctx, &t, ws, history, no_checks, "cli", reason.clone()).await.unwrap();
        assert_eq!(out.close_state, "canceled");
        assert_eq!(out.reason.as_deref(), Some(reason.as_str()));
        let md = std::fs::read_to_string(&out.history_path).unwrap();
        assert!(md.contains("- close_state: **canceled**"), "{md}");
        assert!(md.contains(&format!("- Work kept on branch sandbar/{} in app at {agent_commit}", f.task)), "{md}");
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_cancel_after_only_one_of_two_repositories_landed_closes_canceled() {
        let f = round_fixture("api-cancel-partial");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let g = |d: &Path, a: &[&str]| crate::project::git(d, a).unwrap();
        let app_base = f.store.blocking().task(&f.task).await.unwrap().unwrap().worktrees[0]["base_commit"].as_str().unwrap().to_owned();

        std::fs::write(f.wt.join("f"), "two").unwrap();
        g(&f.wt, &["add", "-A"]);
        g(&f.wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);
        let app_commit = g(&f.wt, &["rev-parse", "HEAD"]);
        g(&f.repo, &["update-ref", "refs/heads/main", &app_commit, &app_base]);

        let lib = ws.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        g(&lib, &["init", "-q", "-b", "main"]);
        std::fs::write(lib.join("f"), "one").unwrap();
        g(&lib, &["add", "-A"]);
        g(&lib, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let lib_base = g(&lib, &["rev-parse", "HEAD"]);
        let task_dir = f.run_dir.parent().unwrap();
        let lib_wt = crate::types::task_worktree_dir(task_dir, &f.task, "lib");
        crate::worktrees::create(&lib, &lib_wt, &lib_base).unwrap();
        std::fs::write(lib_wt.join("f"), "two").unwrap();
        g(&lib_wt, &["add", "-A"]);
        g(&lib_wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "two"]);

        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        f.store.set_worktrees(&f.task, &[
            json!({"repo": "app", "branch": "main", "base_commit": app_base, "commit": null}),
            json!({"repo": "lib", "branch": "main", "base_commit": lib_base, "commit": null}),
        ]).unwrap();
        let t = crate::store::TaskRow { worktrees: json!([
            {"repo": "app", "branch": "main", "base_commit": app_base, "commit": null},
            {"repo": "lib", "branch": "main", "base_commit": lib_base, "commit": null},
        ]), ..t };
        assert_eq!(landed_changes(&t, &ws, &f.run_dir), None, "app landed but lib did not: a partial landing");

        let (history, no_checks) = history_for_task(&f.ctx, &t).await.unwrap();
        let reason = format!("cancelled through POST /v1/tasks/{}/cancel", f.task);
        let out = close_after_cancel(&f.ctx, &t, &ws, history, no_checks, "cli", reason.clone()).await.unwrap();
        assert_eq!(out.close_state, "canceled", "a partial landing must not be promoted to completed: {:?}", out.reason);
        assert_eq!(out.reason.as_deref(), Some(reason.as_str()));
        let md = std::fs::read_to_string(&out.history_path).unwrap();
        assert!(md.contains("- close_state: **canceled**"), "{md}");
        assert!(!md.contains(CANCEL_AFTER_LANDING_NOTE), "the B3 note belongs only to a fully landed task: {md}");
        assert_eq!(f.store.blocking().task(&f.task).await.unwrap().unwrap().close_state.as_deref(), Some("canceled"));
        let _ = std::fs::remove_dir_all(f.d);
    }

    #[tokio::test]
    async fn a_stop_without_a_round_is_refused_with_409_and_names_cancel() {
        let f = round_fixture("api-stop-no-round");
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        let cases: Vec<(&str, Option<Value>)> = vec![
            ("awaiting_ruling", Some(json!({"state": "awaiting_ruling", "waiting_approval": true, "round_active": false}))),
            ("verifying", Some(json!({"state": "verifying", "detail": "verifying", "round_active": false}))),
            ("running", Some(json!({"state": "running", "detail": "land-only: repository app", "round_active": false}))),
            ("running", None),
        ];
        for (state, wf) in cases {
            let e = stop_round(&f.ctx, &t, state, wf.as_ref()).await.err().expect("there is no round to stop");
            assert_eq!(e.status, StatusCode::CONFLICT, "{state}: {}", e.message);
            assert_eq!(e.code, "no-round-running", "{state}: {}", e.message);
            assert!(e.message.contains("cancel"), "the refusal names the other action: {}", e.message);
        }
        assert!(!f.run_dir.join("stop").exists(), "a refused stop writes no marker");
        assert_eq!(f.store.blocking().task(&f.task).await.unwrap().unwrap().close_state, None, "a refused stop changes nothing");
        let _ = std::fs::remove_dir_all(f.d);
    }
