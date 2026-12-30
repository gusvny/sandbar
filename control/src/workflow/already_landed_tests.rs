    use super::*;
    use crate::activities::{perform_close, Ctx};
    use crate::events::EventLog;
    use crate::gateway::Gateway;
    use crate::store::{Store, TaskRow};

    fn land_out(commit: &str, outcome: &str, detail: &str) -> LandOut {
        LandOut {
            receipt: json!({"detail": detail}),
            landed: json!({"repo": "app", "commit": commit, "branch": "main"}),
            activity_id: 1,
            previous_tip: None,
            outcome: outcome.to_owned(),
        }
    }

    #[test]
    fn a_green_and_an_already_landed_result_are_both_a_landed_repository() {
        assert_eq!(
            LandAttempt::landed(&land_out("c1", "already-landed", "already landed: refs/heads/main is at c1; nothing moved")),
            LandAttempt::Landed { sha: "c1".into(), already: true }
        );
        assert_eq!(LandAttempt::landed(&land_out("c2", "green", "landed c2 on main")), LandAttempt::Landed { sha: "c2".into(), already: false });
        assert_eq!(
            LandAttempt::landed(&land_out("c3", "", "already landed: refs/heads/main is at c3; nothing moved")),
            LandAttempt::Landed { sha: "c3".into(), already: true }
        );
    }

    #[tokio::test]
    async fn an_already_landed_retry_after_a_failure_completes_the_task() {
        let d = crate::test_dir("workflow-land-retry-already");
        let store = Store::open(&d.join("home")).unwrap();
        store
            .insert_task(&TaskRow {
                id: "t-already".into(),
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
                workflow_id: Some("wf".into()),
                worktrees: json!([{"repo": "app", "branch": "main", "base_commit": "b0", "commit": null}]),
                rounds: 0,
                close_state: None,
                modified_at: crate::store::now(),
                interrupts: 0, bases: serde_json::json!({}),
            })
            .unwrap();

        let mut stub = vec![
            Err("container ended by a signal".to_owned()),
            Ok(land_out("c1", "already-landed", "already landed: refs/heads/main is at c1; nothing moved")),
        ]
        .into_iter();
        let mut landed: Vec<(String, String)> = Vec::new();
        let mut attempts = 0;
        loop {
            let Some(result) = stub.next() else { panic!("the stub land activity ran out of attempts without a landing") };
            attempts += 1;
            let (id, row_attempt) = store.start_land_activity("t-already", Some(1)).unwrap();
            assert_eq!(row_attempt, attempts, "each real attempt opens its own row");
            match result {
                Err(reason) => store.finish_land_activity(id, 0.1, "error", Some(&reason)).unwrap(),
                Ok(out) => match LandAttempt::landed(&out) {
                    LandAttempt::Landed { sha, already } => {
                        assert!(already, "the second attempt found main already at the task's commit");
                        store.finish_land_activity(id, 0.1, "already-landed", None).unwrap();
                        store.set_worktree_commit("t-already", "app", &sha).unwrap();
                        landed.push(("app".to_owned(), sha));
                        break;
                    }
                    LandAttempt::Failed { reason, .. } => panic!("a successful land activity must not classify as failed: {reason}"),
                },
            }
        }

        let run_dir = d.join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.clone() };
        let out = perform_close(
            &ctx,
            CloseIn {
                task: "t-already".into(),
                project: "demo".into(),
                workspace: String::new(),
                title: "t".into(),
                desc: "d".into(),
                spec_files: Vec::new(),
                close_state: "completed".into(),
                reason: None,
                landed: landed.clone(),
                history: json!({"kind": "local", "dir": d.join("history").to_string_lossy(), "run_dir": run_dir.to_string_lossy()}),
                token_ids: Vec::new(),
                rounds: 1,
                no_checks: false,
                actor: None,
                review_note: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(out.close_state, "completed", "the already-landed retry must not wait for a person: {:?}", out.reason);
        let history = std::fs::read_to_string(&out.history_path).unwrap();
        assert!(history.contains("t-already") && history.contains("c1"), "the history names the task and the landed commit:\n{history}");
        let rows = store.activities_of("t-already").unwrap();
        let lands: Vec<_> = rows.iter().filter(|r| r.kind == "land").collect();
        assert_eq!(lands.len(), 2, "one land row per real attempt, not one per outcome");
        assert_eq!(lands.iter().map(|r| r.status.as_deref()).collect::<Vec<_>>(), vec![Some("error"), Some("already-landed")]);
        assert_eq!(lands.iter().map(|r| r.attempt).collect::<Vec<_>>(), vec![Some(1), Some(2)]);
        let _ = std::fs::remove_dir_all(d);
    }
