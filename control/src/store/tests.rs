    use super::*;

    mod read_pool;

    fn tmp() -> Store {
        let d = crate::test_dir("store-test");
        let _ = std::fs::remove_dir_all(&d);
        Store::open(&d).unwrap()
    }

    #[test]
    fn task_round_trip_and_close_is_idempotent() {
        let s = tmp();
        let t = TaskRow {
            id: "251129-aB3d".into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: now(),
            tags: serde_json::json!(["x"]), title: "t".into(), desc: "d".into(), spec_files: serde_json::json!([]),
            model_overrides: serde_json::json!({}), workflow: "quickdev".into(), workflow_id: None,
            worktrees: serde_json::json!([{"repo":"app","branch":"main","base_commit":"abc"}]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
        };
        s.insert_task(&t).unwrap();
        assert!(s.insert_task(&t).is_err(), "a second insert with the same id must be an error");
        s.set_worktree_commit(&t.id, "app", "def").unwrap();
        let got = s.task(&t.id).unwrap().unwrap();
        assert_eq!(got.worktrees[0]["commit"], "def");
        assert!(s.close_task(&t.id, "completed", 1).unwrap());
        assert!(!s.close_task(&t.id, "canceled", 1).unwrap(), "closing twice must not change the state");
        assert_eq!(s.task(&t.id).unwrap().unwrap().close_state.as_deref(), Some("completed"));
        assert!(s.open_tasks().unwrap().is_empty());
    }

    #[test]
    fn activity_rows_append_in_order() {
        let s = tmp();
        let a = s.start_activity("t1", "agent", Some(1)).unwrap();
        s.finish_activity(a, 1.5, "done", Some(&serde_json::json!({"input":10,"output":2,"cached":0})), Some(3)).unwrap();
        let b = s.start_activity("t1", "verify", Some(1)).unwrap();
        s.finish_activity(b, 0.2, "green", None, None).unwrap();
        let rows = s.activities_of("t1").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].tokens.as_ref().unwrap()["input"], 10);
        assert!(rows[0].elapsed_s.unwrap() > 0.0);
        assert_eq!(rows[1].id, b);
    }

    #[test]
    fn a_land_refused_three_times_leaves_three_rows_with_attempts_1_to_3() {
        let s = tmp();
        let reasons = ["first refusal", "second refusal", "landing would not be a fast-forward"];
        let elapsed = [0.5, 0.75, 1.526787959];
        let mut ids = Vec::new();
        for (i, reason) in reasons.iter().enumerate() {
            let (id, attempt) = s.start_land_activity("t-land-fail", Some(1)).unwrap();
            ids.push(id);
            assert_eq!(attempt, i as i64 + 1, "each start is the next attempt");
            s.finish_land_activity(id, elapsed[i], "error", Some(reason)).unwrap();
        }
        assert_ne!(ids[0], ids[1], "every attempt is its own row");
        let rows = s.activities_of("t-land-fail").unwrap();
        let lands: Vec<_> = rows.iter().filter(|r| r.kind == "land").collect();
        assert_eq!(lands.len(), 3, "one row per attempt");
        for (i, row) in lands.iter().enumerate() {
            assert_eq!(row.attempt, Some(i as i64 + 1));
            assert_eq!(row.status.as_deref(), Some("error"));
            assert_eq!(row.reason.as_deref(), Some(reasons[i]), "each row keeps its own reason");
            assert!((row.elapsed_s.unwrap() - elapsed[i]).abs() < 1e-9, "each row keeps its own elapsed time, not another attempt's");
        }
        assert!(lands[0].elapsed_s != lands[1].elapsed_s && lands[1].elapsed_s != lands[2].elapsed_s, "the three rows do not share one duration");
    }

    #[test]
    fn a_new_land_round_still_counts_the_next_attempt() {
        let s = tmp();
        let (first, a1) = s.start_land_activity("t-land-rounds", Some(1)).unwrap();
        assert_eq!(a1, 1);
        s.finish_land_activity(first, 0.1, "error", Some("first refusal")).unwrap();
        let (second, a2) = s.start_land_activity("t-land-rounds", Some(2)).unwrap();
        assert_eq!(a2, 2);
        s.finish_land_activity(second, 0.2, "error", Some("second refusal")).unwrap();
        let rows = s.activities_of("t-land-rounds").unwrap();
        let lands: Vec<_> = rows.iter().filter(|r| r.kind == "land").collect();
        assert_eq!(lands.len(), 2);
        assert_eq!(lands.iter().map(|r| r.round).collect::<Vec<_>>(), vec![Some(1), Some(2)]);
        assert_eq!(lands.iter().map(|r| r.attempt).collect::<Vec<_>>(), vec![Some(1), Some(2)], "the next approval keeps counting attempts");
        assert_eq!(s.activity_count_of_kind("t-land-rounds", "land").unwrap(), 2);
    }

    #[test]
    fn a_land_refused_once_leaves_one_error_row_with_attempt_1() {
        let s = tmp();
        let (id, attempt) = s.start_land_activity("t-land-refused-once", Some(1)).unwrap();
        assert_eq!(attempt, 1);
        s.finish_land_activity(id, 0.4, "error", Some("land refused: workspace is not clean")).unwrap();
        let rows = s.activities_of("t-land-refused-once").unwrap();
        let lands: Vec<_> = rows.iter().filter(|r| r.kind == "land").collect();
        assert_eq!(lands.len(), 1, "one approval, one land attempt, one row");
        assert_eq!(lands[0].attempt, Some(1));
        assert_eq!(lands[0].status.as_deref(), Some("error"));
        assert_eq!(lands[0].reason.as_deref(), Some("land refused: workspace is not clean"));
        assert!((lands[0].elapsed_s.unwrap() - 0.4).abs() < 1e-9);
    }

    #[test]
    fn a_land_that_succeeds_on_the_second_attempt_leaves_an_error_row_and_a_green_row() {
        let s = tmp();
        let (first, a1) = s.start_land_activity("t-land-retry", Some(1)).unwrap();
        assert_eq!(a1, 1);
        s.finish_land_activity(first, 0.2, "error", Some("first refusal")).unwrap();
        let (second, a2) = s.start_land_activity("t-land-retry", Some(1)).unwrap();
        assert_ne!(first, second);
        assert_eq!(a2, 2);
        s.finish_land_activity(second, 0.3, "green", None).unwrap();
        let rows = s.activities_of("t-land-retry").unwrap();
        let lands: Vec<_> = rows.iter().filter(|r| r.kind == "land").collect();
        assert_eq!(lands.len(), 2);
        assert_eq!((lands[0].attempt, lands[0].status.as_deref(), lands[0].reason.as_deref()), (Some(1), Some("error"), Some("first refusal")), "the earlier row is untouched by the success");
        assert_eq!((lands[1].attempt, lands[1].status.as_deref(), lands[1].reason.clone()), (Some(2), Some("green"), None));
    }

    #[test]
    fn a_land_that_succeeds_at_once_leaves_one_row_with_attempt_1() {
        let s = tmp();
        let (id, attempt) = s.start_land_activity("t-land-once", Some(1)).unwrap();
        assert_eq!(attempt, 1);
        s.finish_land_activity(id, 0.25, "green", None).unwrap();
        let rows = s.activities_of("t-land-once").unwrap();
        let lands: Vec<_> = rows.iter().filter(|r| r.kind == "land").collect();
        assert_eq!(lands.len(), 1);
        assert_eq!(lands[0].attempt, Some(1));
        assert_eq!(lands[0].status.as_deref(), Some("green"));
        assert_eq!(lands[0].reason, None);
    }

    #[test]
    fn the_first_attempt_of_any_step_is_1_and_retries_count_up_per_round() {
        let s = tmp();
        assert_eq!(s.start_activity("t", "agent", Some(1)).unwrap(), s.start_activity("t", "verify:tests", Some(1)).unwrap() - 1);
        let a = s.start_activity("t", "verify:tests", Some(1)).unwrap();
        let b = s.start_activity("t", "verify:tests", Some(2)).unwrap();
        let c = s.start_activity("t", "verify:tests", Some(2)).unwrap();
        assert_eq!(s.activity(a).unwrap().unwrap().attempt, Some(2), "second attempt in round 1");
        assert_eq!(s.activity(b).unwrap().unwrap().attempt, Some(1), "a new round starts again at 1");
        assert_eq!(s.activity(c).unwrap().unwrap().attempt, Some(2));
    }

    #[test]
    fn an_interrupted_round_is_marked_once_and_counted_up_to_the_limit() {
        let s = tmp();
        let t = TaskRow {
            id: "261203-t".into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: now(),
            tags: serde_json::json!([]), title: "t".into(), desc: "d".into(), spec_files: serde_json::json!([]),
            model_overrides: serde_json::json!({}), workflow: "quickdev".into(), workflow_id: None,
            worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
        };
        s.insert_task(&t).unwrap();
        assert_eq!(s.task(&t.id).unwrap().unwrap().interrupts, 0);

        let old = s.start_activity(&t.id, "agent", Some(1)).unwrap();
        s.set_activity_tokens(old, &serde_json::json!({"token_id": "tok-1"}), None).unwrap();
        let serve_started = s.activity(old).unwrap().unwrap().started_at;
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let mine = s.start_activity(&t.id, "agent", Some(2)).unwrap();
        let leftovers = s.open_rounds_before(&serve_started).unwrap();
        assert_eq!(leftovers.iter().map(|r| r.id).collect::<Vec<_>>(), vec![old], "the row that started no later than the serve did, and not the one after it");

        let (count, counted) = s.mark_round_interrupted(&t.id, "agent", 1, "interrupted: the control plane restarted while the round ran (the serve process changed) (cause: infrastructure)", "infrastructure", 3, false, "serve start").unwrap();
        assert_eq!((count, counted), (0, false));
        let row = s.activity(old).unwrap().unwrap();
        assert_eq!(row.status.as_deref(), Some("error"), "the step no longer reads as running");
        assert!(row.reason.as_deref().unwrap().contains("serve process changed") && row.reason.as_deref().unwrap().ends_with("(cause: infrastructure)"), "{:?}", row.reason);
        assert_eq!(row.result.as_ref().unwrap()["interrupted"], serde_json::json!(true));
        assert_eq!(row.result.as_ref().unwrap()["cause"], serde_json::json!("infrastructure"));
        assert_eq!(row.result.as_ref().unwrap()["interrupted_by"], serde_json::json!("serve start"));
        assert!(row.result.as_ref().unwrap().get("counted").is_none());
        assert!(s.open_rounds_before(&serve_started).unwrap().is_empty(), "it is no longer open");
        assert_eq!(s.activity(mine).unwrap().unwrap().status, None, "a round of this process is not touched");

        let (count, counted) = s.mark_round_interrupted(&t.id, "agent", 1, "agent: sse error: interrupted", "infrastructure", 3, true, "workflow").unwrap();
        assert_eq!((count, counted), (1, true));
        assert_eq!(s.mark_round_interrupted(&t.id, "agent", 1, "again", "infrastructure", 3, true, "workflow").unwrap(), (1, false), "the same round is never counted twice");
        let row = s.activity(old).unwrap().unwrap();
        assert!(row.reason.as_deref().unwrap().starts_with("interrupted: the control plane restarted while the round ran"), "the serve start's words stay: the more precise reason is the one a person reads: {:?}", row.reason);
        assert_eq!(row.result.as_ref().unwrap()["counted"], serde_json::json!(true), "the workflow's recording of the same round counts it on the row");
        assert_eq!(row.result.as_ref().unwrap()["interrupted_by"], serde_json::json!("serve start"), "who said it first stays on the row");
        assert_eq!(s.task(&t.id).unwrap().unwrap().interrupts, 1);

        let live = s.start_activity(&t.id, "agent", Some(5)).unwrap();
        s.finish_activity(live, 1.5, "failed", None, None).unwrap();
        s.mark_round_interrupted(&t.id, "agent", 5, "agent: sse error: interrupted", "infrastructure", 3, true, "workflow").unwrap();
        let row = s.activity(live).unwrap().unwrap();
        assert_eq!((row.reason.as_deref(), row.status.as_deref()), (Some("agent: sse error: interrupted"), Some("failed")));
        assert_eq!(row.result.as_ref().unwrap()["interrupted_by"], serde_json::json!("workflow"));
        assert_eq!(s.mark_round_interrupted(&t.id, "agent", 5, "again", "infrastructure", 3, true, "workflow").unwrap(), (2, false));
        assert_eq!(s.activity(live).unwrap().unwrap().reason.as_deref(), Some("agent: sse error: interrupted"));

        let second = s.start_activity(&t.id, "agent", Some(2)).unwrap();
        s.finish_activity(second, 1.5, "failed", None, None).unwrap();
        let third = s.start_activity(&t.id, "agent", Some(3)).unwrap();
        s.finish_activity(third, 1.5, "failed", None, None).unwrap();
        let fourth = s.start_activity(&t.id, "agent", Some(4)).unwrap();
        s.finish_activity(fourth, 1.5, "failed", None, None).unwrap();
        assert_eq!(s.mark_round_interrupted(&t.id, "agent", 2, "agent: http error 502: Bad Gateway", "infrastructure", 3, true, "workflow").unwrap(), (3, true), "the third interruption: the counter reaches the limit");
        assert_eq!(s.mark_round_interrupted(&t.id, "agent", 3, "run_agent timed out", "infrastructure", 3, true, "workflow").unwrap(), (3, true), "the counter stops at three; a later interrupted round is still said on its row");
        assert_eq!(s.mark_round_interrupted(&t.id, "agent", 4, "again", "infrastructure", 3, true, "workflow").unwrap(), (3, true));
        assert_eq!(s.activity(second).unwrap().unwrap().status.as_deref(), Some("failed"), "a finished round keeps the status it ended with");
        assert_eq!(s.activity(second).unwrap().unwrap().result.as_ref().unwrap()["interrupted"], serde_json::json!(true));
        assert_eq!(s.task(&t.id).unwrap().unwrap().interrupts, 3);
        assert_eq!(s.last_activity_of_round(&t.id, "agent", 2).unwrap().unwrap().id, second);
        assert!(s.last_activity_of_round(&t.id, "review", 1).unwrap().is_none());
        assert_eq!(s.mark_round_interrupted(&t.id, "review", 1, "review activity failed: timed out", "infrastructure", 3, true, "workflow").unwrap(), (3, true));
    }

    #[test]
    fn the_owner_migration_backfills_only_bare_name_creators_and_task_cols_round_trip() {
        let d = crate::test_dir("store-owner-migration");
        std::fs::create_dir_all(&d).unwrap();
        {
            let c = Connection::open(d.join("sandbar.db")).unwrap();
            c.execute_batch(
                "CREATE TABLE task (
                    id TEXT PRIMARY KEY, project TEXT NOT NULL, created_by TEXT NOT NULL,
                    created_at TEXT NOT NULL, tags TEXT NOT NULL, title TEXT NOT NULL, desc TEXT NOT NULL,
                    spec_files TEXT NOT NULL, model_overrides TEXT NOT NULL, workflow TEXT NOT NULL,
                    workflow_id TEXT, worktrees TEXT NOT NULL, rounds INTEGER NOT NULL DEFAULT 0,
                    close_state TEXT, modified_at TEXT NOT NULL
                );",
            ).unwrap();
            for (id, by) in [("old-host", "host"), ("old-session", "session:251130-aB3d"), ("old-bot", "nightwatch"), ("old-empty", "")] {
                c.execute(
                    "INSERT INTO task(id, project, created_by, created_at, tags, title, desc, spec_files, model_overrides, workflow, worktrees, rounds, modified_at)
                     VALUES (?1, 'p', ?2, '2026-01-01T00:00:00Z', '[]', ?1, 'd', '[]', '{}', 'quickdev', '[]', 0, '2026-01-01T00:00:00Z')",
                    params![id, by],
                ).unwrap();
            }
        }
        let s = Store::open(&d).unwrap();
        assert_eq!(s.task("old-host").unwrap().unwrap().owner, None, "a person's old task keeps no owner");
        assert_eq!(s.task("old-session").unwrap().unwrap().owner, None, "session:* is not a bare name");
        assert_eq!(s.task("old-empty").unwrap().unwrap().owner, None);
        assert_eq!(s.task("old-bot").unwrap().unwrap().owner.as_deref(), Some("nightwatch"), "a bare name is the unambiguous owner");

        let t = TaskRow {
            id: "261204-ownR".into(), project: "p".into(), created_by: "nightwatch".into(),
            owner: Some("nightwatch".into()), created_at: now(), tags: serde_json::json!([]),
            title: "t".into(), desc: "d".into(), spec_files: serde_json::json!([]),
            model_overrides: serde_json::json!({}), workflow: "quickdev".into(), workflow_id: None,
            worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
        };
        s.insert_task(&t).unwrap();
        let got = s.task(&t.id).unwrap().unwrap();
        assert_eq!(got.owner.as_deref(), Some("nightwatch"), "TASK_COLS round-trips owner");
        assert_eq!(s.tasks_owned_by("p", "nightwatch").unwrap(), 2);
        assert_eq!(s.tasks_owned_by("p", "host").unwrap(), 0, "a person's task is not owned by a bot");
    }

    #[test]
    fn a_taken_back_task_is_not_owned_again_when_the_store_opens_another_connection() {
        let d = crate::test_dir("store-owner-take-back");
        let s = Store::open(&d).unwrap();
        let t = TaskRow {
            id: "261204-b0tT".into(), project: "p".into(), created_by: "nightwatch".into(),
            owner: Some("nightwatch".into()), created_at: now(), tags: serde_json::json!([]),
            title: "t".into(), desc: "d".into(), spec_files: serde_json::json!([]),
            model_overrides: serde_json::json!({}), workflow: "quickdev".into(), workflow_id: None,
            worktrees: serde_json::json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": "b", "commit": null}]),
            rounds: 1, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
        };
        s.insert_task(&t).unwrap();
        let record = serde_json::json!({"actor": "host", "from": "nightwatch", "to": null, "line": "you took this back from nightwatch"});
        s.assign_owner(&t.id, None, &record).unwrap();
        assert_eq!(s.task(&t.id).unwrap().unwrap().owner, None, "the person has it");
        drop(s);

        let opened = Store::open(&d).unwrap();
        assert_eq!(opened.task(&t.id).unwrap().unwrap().owner, None, "a take-back is not undone when the store opens again");
        let second = opened.reopen().unwrap();
        let got = second.task(&t.id).unwrap().unwrap();
        assert_eq!(got.owner, None, "nor when a second connection opens while serve runs");
        assert_eq!(got.created_by, "nightwatch", "the bot still opened the task and is still its signer");
        assert_eq!(second.activities_of(&t.id).unwrap().iter().filter(|a| a.kind == "owner").count(), 1, "and no second owner row is written");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_open_task_a_hand_back_moved_onto_the_project_branch_gets_its_bot_branch_back_on_load() {
        let d = crate::test_dir("store-landing-target-migration");
        let s = Store::open(&d).unwrap();
        let row = |id: &str, created_by: &str, owner: Option<&str>, branch: &str, close: Option<&str>, workflow: &str| TaskRow {
            id: id.into(), project: "p".into(), created_by: created_by.into(), owner: owner.map(str::to_owned), created_at: now(), tags: serde_json::json!([]),
            title: "t".into(), desc: "d".into(), spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: workflow.into(), workflow_id: None,
            worktrees: serde_json::json!([{"repo": "app", "branch": branch, "base_commit": "b", "commit": null, "merge_request": null}, {"repo": "lib", "branch": branch, "base_commit": "b", "commit": "c"}]),
            rounds: 1, close_state: close.map(str::to_owned), modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
        };
        for t in [
            row("261205-bIE2", "nightwatch", None, "main", None, "quickdev"),
            row("261205-NblY", "nightwatch", Some("watcher"), "bot/watcher", None, "quickdev"),
            row("261205-closed", "nightwatch", None, "main", Some("completed"), "quickdev"),
            row("261205-pErS", "host", None, "main", None, "quickdev"),
            row("261205-tAKE", "host", Some("nightwatch"), "main", None, "quickdev"),
            row("261205-mErG", "nightwatch", Some("nightwatch"), "main", None, "merge"),
            row("261205-sEss", "session:abc", None, "main", None, "quickdev"),
            row("261205-kEPT", "nightwatch", Some("nightwatch"), "bot/nightwatch", None, "quickdev"),
            TaskRow {
                id: "261205-bAdJ".into(), project: "p".into(), created_by: "nightwatch".into(), owner: None, created_at: now(), tags: serde_json::json!([]),
                title: "t".into(), desc: "d".into(), spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(), workflow_id: None,
                worktrees: serde_json::json!([]), rounds: 1, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            },
        ] {
            s.insert_task(&t).unwrap();
        }
        drop(s);
        let opened = Store::open(&d).unwrap();
        let branches = |id: &str| opened.task(id).unwrap().unwrap().worktrees.as_array().unwrap().iter().map(|w| w["branch"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(branches("261205-bIE2"), vec!["bot/nightwatch", "bot/nightwatch"], "a handed-back task lands on its bot's branch again");
        assert_eq!(branches("261205-NblY"), vec!["bot/nightwatch", "bot/nightwatch"], "handed to another bot: the creating bot's branch, not the new owner's");
        assert_eq!(branches("261205-closed"), vec!["main", "main"], "a closed task is not touched");
        assert_eq!(branches("261205-pErS"), vec!["main", "main"], "a person's task keeps the project's branch");
        assert_eq!(branches("261205-tAKE"), vec!["main", "main"], "a person's task a bot owns lands where it was opened");
        assert_eq!(branches("261205-mErG"), vec!["main", "main"], "a merge ticket's branch is the project's, whoever opened the ticket");
        assert_eq!(branches("261205-sEss"), vec!["main", "main"], "session:* is not a bot's name");
        assert_eq!(branches("261205-kEPT"), vec!["bot/nightwatch", "bot/nightwatch"], "already right: unchanged");
        assert!(opened.task("261205-bAdJ").unwrap().unwrap().worktrees.as_array().unwrap().is_empty(), "a row without worktree entries is left alone");
        let moved = opened.task("261205-bIE2").unwrap().unwrap();
        assert_eq!((moved.owner.as_deref(), moved.created_by.as_str()), (None, "nightwatch"), "who decides is not the migration's to change");
        assert_eq!(moved.worktrees[1]["commit"], "c", "the rest of each entry is kept");
        drop(opened);
        let again = Store::open(&d).unwrap();
        assert_eq!(again.task("261205-bIE2").unwrap().unwrap().worktrees, moved.worktrees, "a second open changes nothing more");
        let second = again.reopen().unwrap();
        assert_eq!(second.task("261205-NblY").unwrap().unwrap().worktrees[0]["branch"], "bot/nightwatch", "a second connection repairs the same way");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn tasks_owned_by_counts_only_the_bots_own_project() {
        let s = tmp();
        let task = |id: &str, project: &str, owner: Option<&str>| TaskRow {
            id: id.into(), project: project.into(), created_by: owner.unwrap_or("host").into(),
            owner: owner.map(str::to_owned), created_at: now(), tags: serde_json::json!([]),
            title: "t".into(), desc: "d".into(), spec_files: serde_json::json!([]),
            model_overrides: serde_json::json!({}), workflow: "quickdev".into(), workflow_id: None,
            worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
        };
        s.insert_task(&task("261204-aA01", "a", Some("nightwatch"))).unwrap();
        s.insert_task(&task("261204-bB01", "b", Some("nightwatch"))).unwrap();
        s.insert_task(&task("261204-bB02", "b", Some("nightwatch"))).unwrap();
        s.insert_task(&task("261204-bHo1", "b", None)).unwrap();
        assert_eq!(s.tasks_owned_by("a", "nightwatch").unwrap(), 1, "project a's own task only");
        assert_eq!(s.tasks_owned_by("b", "nightwatch").unwrap(), 2, "project b's own two tasks only");
        assert_eq!(s.tasks_owned_by("c", "nightwatch").unwrap(), 0, "a project with no such bot owns nothing");
        assert_eq!(s.tasks_owned_by("b", "host").unwrap(), 0, "a person's task is nobody's");
    }

    #[test]
    fn a_bot_name_is_unique_per_project_and_only_bots_carry_one() {
        let s = tmp();
        let bot = |id: &str, project: &str, name: &str, title: &str| SessionRow {
            id: id.into(), project: project.into(), role: "bot".into(), title: title.into(),
            model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(),
            created_at: now(), ended_at: None, agent_session: None, gateway_token_id: None,
            kind: "bot".into(), path: None, bot_name: Some(name.into()), bot_goal: Some("watch".into()), api_token_hash: None,
        history_window: None,
        history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        };
        s.insert_session(&bot("b1", "p", "nightwatch", "nightwatch (p)")).unwrap();
        assert_eq!(s.bot_by_name("p", "nightwatch").unwrap().unwrap().id, "b1");
        let dup = s.insert_session(&bot("b2", "p", "nightwatch", "nightwatch again"));
        assert!(dup.is_err(), "a second bot with the same name in one project is refused");
        assert!(s.insert_session(&bot("b3", "other", "nightwatch", "nightwatch (other)")).is_ok(), "another project may have the same name");
        assert_eq!(s.bots(Some("p")).unwrap().len(), 1);
        assert_eq!(s.bots(None).unwrap().len(), 2);
        let chat = SessionRow {
            id: "c1".into(), project: "p".into(), role: "developer".into(), title: "Orca".into(),
            model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(),
            created_at: now(), ended_at: None, agent_session: None, gateway_token_id: None,
            kind: "chat".into(), path: None, bot_name: None, bot_goal: None, api_token_hash: None,
        history_window: None,
        history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        };
        s.insert_session(&chat).unwrap();
        assert_eq!(s.bots(Some("p")).unwrap().len(), 1, "a chat session is not a bot");
    }

    fn a_session(id: &str, project: &str, kind: &str, name: Option<&str>, title: &str) -> SessionRow {
        SessionRow {
            id: id.into(), project: project.into(), role: "bot".into(), title: title.into(),
            model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(),
            created_at: now(), ended_at: None, agent_session: None, gateway_token_id: None,
            kind: kind.into(), path: None, bot_name: name.map(str::to_owned), bot_goal: Some("watch".into()), api_token_hash: None,
        history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        }
    }

    fn a_subscription(id: &str, session: &str, active: bool) -> SubscriptionRow {
        SubscriptionRow {
            id: id.into(), session_id: session.into(), source: serde_json::json!({"kind": "time", "name": "fault-suite"}), condition: serde_json::json!({"mode": "interval", "seconds": 3600}), prompt: "look".into(), created_by: "host".into(), created_at: now(), expires_at: None, once: false, active, next_due_at: None, last_event_id: 0, open_event_ids: Vec::new(), coalesced: 0, coalesced_text: None, state: if active { "active".into() } else { "missed".into() }, last_fired_at: None, looked_at: None,
        }
    }

    #[test]
    fn a_reopened_session_is_closed_with_its_successor_its_subscriptions_move_and_the_bot_name_stays_unique() {
        let d = crate::test_dir("store-reopen");
        let _ = std::fs::remove_dir_all(&d);
        let s = Store::open(&d).unwrap();
        s.insert_session(&a_session("b1", "p", "bot", Some("nightwatch"), "nightwatch (p)")).unwrap();
        s.insert_subscription(&a_subscription("b1-sub", "b1", true)).unwrap();
        s.insert_subscription(&a_subscription("b1-old", "b1", false)).unwrap();
        let mut new = a_session("b2", "p", "bot", Some("nightwatch"), "nightwatch (p)");
        new.created_at = "2026-12-14T02:00:00Z".into();
        new.handover = Some(Handover { text: "the suite is green".into(), at: "2026-12-14T02:00:00Z".into(), from_session: "b1".into() });
        new.bot_goal_at = Some("2026-12-14T02:00:00Z".into());
        s.reopen_session("b1", &new, "2026-12-14T02:00:00Z").unwrap();
        let closed = s.session("b1").unwrap().unwrap();
        assert_eq!((closed.ended_at.as_deref(), closed.ended_reason.as_deref(), closed.reopened_as.as_deref()), (Some("2026-12-14T02:00:00Z"), Some("reopened"), Some("b2")));
        assert_eq!((closed.handover, closed.bot_name.as_deref()), (None, Some("nightwatch")), "the closed session keeps its name and gains no hand-over");
        let kept = s.session("b2").unwrap().unwrap();
        assert_eq!((kept.ended_at, kept.ended_reason, kept.reopened_as, kept.bot_goal_at.as_deref()), (None, None, None, Some("2026-12-14T02:00:00Z")));
        assert_eq!(kept.handover, Some(Handover { text: "the suite is green".into(), at: "2026-12-14T02:00:00Z".into(), from_session: "b1".into() }), "the hand-over is kept on the bot's record");
        assert_eq!(s.subscription("b1-sub").unwrap().unwrap().session_id, "b2", "the active subscription moves");
        assert_eq!(s.subscription("b1-old").unwrap().unwrap().session_id, "b2", "and so does one that had already closed");
        assert_eq!(s.subscription("b1-sub").unwrap().unwrap().condition, serde_json::json!({"mode": "interval", "seconds": 3600}), "its condition unchanged");
        assert!(s.subscriptions_of("b1").unwrap().is_empty(), "nothing is left on the closed session");
        assert_eq!(s.subscriptions_of("b2").unwrap().len(), 2);
        assert_eq!(s.bot_by_name("p", "nightwatch").unwrap().unwrap().id, "b2", "the bot is its open session");
        assert_eq!(s.bots(Some("p")).unwrap().iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), vec!["b2"], "the closed session is not listed as a bot again");
        assert_eq!(s.sessions(Some("p"), 10).unwrap().len(), 2, "both sessions stay listed");
        assert!(s.reopen_session("b1", &new, "2026-12-14T03:00:00Z").is_err(), "a closed session is not reopened twice");
        assert!(s.insert_session(&a_session("b3", "p", "bot", Some("nightwatch"), "nightwatch again")).is_err(), "a second open bot of the name is still refused");
        assert!(s.insert_session(&a_session("b3", "other", "bot", Some("nightwatch"), "nightwatch (other)")).is_ok(), "another project may have the same name");
        s.end_session("b2").unwrap();
        assert_eq!(s.bot_by_name("p", "nightwatch").unwrap().unwrap().id, "b2", "with no open session the newest one that is not a reopened predecessor is the bot's");
        assert_eq!(s.bots(Some("p")).unwrap().iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), vec!["b2"], "an ended bot stays listed, saying ended");
    }

    #[test]
    fn a_store_from_before_the_reopen_trades_its_bot_name_index_for_one_over_open_sessions() {
        let d = crate::test_dir("store-reopen-index");
        let _ = std::fs::remove_dir_all(&d);
        let s = Store::open(&d).unwrap();
        s.insert_session(&a_session("b1", "p", "bot", Some("nightwatch"), "nightwatch (p)")).unwrap();
        drop(s);
        let older = rusqlite::Connection::open(d.join("sandbar.db")).unwrap();
        older.execute_batch("DROP INDEX IF EXISTS session_open_bot_name; CREATE UNIQUE INDEX IF NOT EXISTS session_bot_name ON session(project, bot_name) WHERE kind = 'bot' AND bot_name IS NOT NULL").unwrap();
        drop(older);
        let s = Store::open(&d).unwrap();
        s.end_session("b1").unwrap();
        assert!(s.session("b1").unwrap().unwrap().ended_at.is_some());
        s.insert_session(&a_session("b2", "p", "bot", Some("nightwatch"), "nightwatch (p)")).unwrap();
        assert!(s.insert_session(&a_session("b3", "p", "bot", Some("nightwatch"), "nightwatch again")).is_err(), "and the name is still unique among open sessions");
        let indexes: Vec<String> = {
            let c = s.lock_writer();
            let mut st = c.prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND name LIKE 'session_%bot_name'").unwrap();
            st.query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
        };
        assert_eq!(indexes, vec!["session_open_bot_name"], "the index of a store from before is replaced, not left beside the new one");
    }

    #[test]
    fn a_store_from_before_the_sent_files_gains_the_attachment_columns_and_keeps_its_uploads() {
        let d = crate::test_dir("store-attachment-columns");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let older = rusqlite::Connection::open(d.join("sandbar.db")).unwrap();
        older.execute_batch("CREATE TABLE session_attachment (id TEXT PRIMARY KEY, session_id TEXT NOT NULL, name TEXT NOT NULL, media_type TEXT NOT NULL, bytes INTEGER NOT NULL, created_at TEXT NOT NULL); INSERT INTO session_attachment VALUES ('paste-1', 's1', 'paste.png', 'image/png', 4, '2026-12-22T00:00:00Z');").unwrap();
        let columns = |c: &rusqlite::Connection| {
            let mut st = c.prepare("SELECT name FROM pragma_table_info('session_attachment')").unwrap();
            st.query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
        };
        assert_eq!(columns(&older), vec!["id", "session_id", "name", "media_type", "bytes", "created_at"], "the store is the one from before the change");
        drop(older);
        let s = Store::open(&d).unwrap();
        let before = s.session_attachments("s1").unwrap();
        assert_eq!(before.len(), 1, "the upload from before is still listed");
        assert_eq!((before[0].from.as_str(), before[0].note.as_deref(), before[0].source.as_deref()), (crate::attachments::PERSON, None, None), "and reads as the person's, with no note");
        s.insert_session_attachment(&AttachmentRow { id: "att-1".into(), session_id: "s1".into(), name: "lid.3mf".into(), media_type: "model/3mf".into(), bytes: 9, created_at: now(), from: crate::attachments::ASSISTANT.to_owned(), note: Some("the lid".into()), source: Some("/w/lid.3mf".into()) }).unwrap();
        let after = s.session_attachments("s1").unwrap();
        assert_eq!(after.iter().map(|a| (a.id.as_str(), a.from.as_str(), a.note.as_deref())).collect::<Vec<_>>(), vec![("paste-1", "person", None), ("att-1", "assistant", Some("the lid"))], "a sent file is recorded beside it with its note");
        let sent = s.session_attachment("s1", "att-1").unwrap().unwrap();
        assert_eq!(sent.source.as_deref(), Some("/w/lid.3mf"), "and found by id with where it came from");
    }

    #[test]
    fn session_api_tokens_are_stored_only_as_hashes_and_the_sessions_open_tasks_are_listed() {
        let s = tmp();
        let token = crate::sessions::new_api_token();
        let hash = crate::sessions::api_token_hash(&token);
        let row = SessionRow { id: "251130-t0k3".into(), project: "p".into(), role: "developer".into(), title: "Orca".into(), model: "deepseek-v4-flash".into(), thinking: "medium".into(), permission: "workspace-write".into(), created_at: now(), ended_at: None, agent_session: None, gateway_token_id: None, kind: "chat".into(), path: None, bot_name: None, bot_goal: None, api_token_hash: Some(hash.clone()) , history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None };
        s.insert_session(&row).unwrap();
        let got = s.session(&row.id).unwrap().unwrap();
        assert_eq!(got.api_token_hash.as_deref(), Some(hash.as_str()));
        assert_ne!(got.api_token_hash.as_deref(), Some(token.as_str()), "the raw token is not in the session row");
        assert_eq!(s.session_by_api_token_hash(&hash).unwrap().unwrap().id, row.id);
        assert!(s.session_by_api_token_hash("not-a-hash").unwrap().is_none());

        let task = |id: &str, created_at: &str, close: Option<&str>| TaskRow {
            id: id.into(), project: "p".into(), created_by: format!("session:{}", row.id), owner: None, created_at: created_at.into(),
            tags: serde_json::json!([]), title: id.into(), desc: "d".into(), spec_files: serde_json::json!([]),
            model_overrides: serde_json::json!({}), workflow: "quickdev".into(), workflow_id: None,
            worktrees: serde_json::json!([]), rounds: 0, close_state: close.map(str::to_owned), modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
        };
        s.insert_task(&task("t-open", "2026-12-04T00:00:00Z", None)).unwrap();
        s.insert_task(&task("t-closed", "2026-12-04T00:00:01Z", Some("completed"))).unwrap();
        assert_eq!(s.session_task_ids(&row.id).unwrap(), vec!["t-closed".to_owned(), "t-open".to_owned()], "the session's tasks, newest first");
        let open = s.open_tasks_of("p", 10).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, "t-open");
        assert!(s.open_tasks_of("other", 10).unwrap().is_empty());
    }

    #[test]
    fn a_project_with_an_open_task_is_not_removed() {
        let s = tmp();
        s.upsert_project("p", "/w").unwrap();
        s.insert_task(&TaskRow { id: "t1".into(), project: "p".into(), created_by: "host".into(), owner: None, created_at: now(), tags: serde_json::json!([]), title: "t".into(), desc: "".into(), spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(), workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}) }).unwrap();
        assert!(!s.delete_project("p").unwrap(), "refused while a task is open");
        assert!(s.project("p").unwrap().is_some());
        s.close_task("t1", "canceled", 1).unwrap();
        assert!(s.delete_project("p").unwrap());
        assert!(s.project("p").unwrap().is_none());
        assert_eq!(s.task("t1").unwrap().unwrap().project, "p", "the task rows and their activity stay");
    }

    #[test]
    fn tag_filter_matches_elements_only() {
        let s = tmp();
        for (id, tags) in [("t1", serde_json::json!(["ui", "bug"])), ("t2", serde_json::json!(["api"]))] {
            s.insert_task(&TaskRow { id: id.into(), project: "p".into(), created_by: "host".into(), owner: None, created_at: now(), tags, title: id.into(), desc: "".into(), spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(), workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}) }).unwrap();
        }
        let got = s.tasks(Some("p"), Some(&["bug".to_owned()]), 10).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "t1");
    }

    #[test]
    fn sessions_and_messages_round_trip_and_end_is_idempotent() {
        let s = tmp();
        let a = SessionRow { id: "251130-aB3d".into(), project: "p".into(), role: "developer".into(), title: "Dolphin".into(), model: "deepseek-v4-flash".into(), thinking: "medium".into(), permission: "workspace-write".into(), created_at: now(), ended_at: None, agent_session: None, gateway_token_id: None, kind: "chat".into(), path: None, bot_name: None, bot_goal: None, api_token_hash: None , history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None };
        s.insert_session(&a).unwrap();
        assert!(s.insert_session(&a).is_err(), "a second session with the same id must be an insert error");
        s.insert_session(&SessionRow { id: "251130-zZ9y".into(), project: "other".into(), title: "Manta".into(), ..a.clone() }).unwrap();
        s.set_session_token(&a.id, "tok-1").unwrap();
        s.set_session_agent_session(&a.id, "pi-session".into()).unwrap();
        let m1 = s.insert_session_message(&SessionMessageRow { meter: None, id: 0, session_id: a.id.clone(), at: now(), role: "user".into(), text: "hello".into(), source: None, model: None, status: None, usage: None, turns: None, context: None, history_cap: None, history_dropped: None, attachments: Some(vec!["251201-aaaa".into()]), tool_calls: None, permission: None }).unwrap();
        let m2 = s.insert_session_message(&SessionMessageRow { meter: None, id: 0, session_id: a.id.clone(), at: now(), role: "assistant".into(), text: "hi".into(), source: None, model: Some("deepseek-v4-flash".into()), status: Some("running".into()), usage: None, turns: None, context: Some("Changes in the working tree".into()), history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None }).unwrap();
        s.update_session_message(m2, "done", Some(&serde_json::json!({"input": 10, "output": 2})), Some(3)).unwrap();
        let msgs = s.session_messages(&a.id).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!((msgs[0].id, msgs[0].role.as_str()), (m1, "user"));
        assert_eq!((msgs[1].status.as_deref(), msgs[1].turns), (Some("done"), Some(3)));
        assert_eq!(msgs[1].usage.as_ref().unwrap()["output"], 2);
        assert_eq!(msgs[1].context.as_deref(), Some("Changes in the working tree"));
        assert_eq!(msgs[1].model.as_deref(), Some("deepseek-v4-flash"));
        assert!(msgs[0].context.is_none(), "the user's own message carries no context");
        assert_eq!(msgs[0].attachments.as_deref(), Some(["251201-aaaa".to_owned()].as_slice()), "the user message records the attachment ids");
        assert_eq!(s.last_session_message(&a.id).unwrap().unwrap().id, m2);
        let got = s.session(&a.id).unwrap().unwrap();
        assert_eq!((got.gateway_token_id.as_deref(), got.agent_session.as_deref()), (Some("tok-1"), Some("pi-session")));
        assert_eq!(got.model, "deepseek-v4-flash");
        assert_eq!(got.title, "Dolphin");
        assert_eq!(got.permission, "workspace-write", "a session starts under the sandbox; the next turn reads the row");
        s.set_session_permission(&a.id, "full-access").unwrap();
        assert_eq!(s.session(&a.id).unwrap().unwrap().permission, "full-access", "the permission is persisted for the next turn");
        assert_eq!(s.sessions(Some("p"), 10).unwrap().len(), 1);
        assert_eq!(s.sessions(None, 10).unwrap().len(), 2);
        assert_eq!(s.open_sessions_of("p").unwrap().len(), 1);
        assert!(s.end_session(&a.id).unwrap(), "the first end takes effect");
        assert!(!s.end_session(&a.id).unwrap(), "ending twice does nothing");
        let got = s.session(&a.id).unwrap().unwrap();
        assert!(got.ended_at.is_some() && got.gateway_token_id.is_none(), "ended: the token id is forgotten");
        assert!(s.open_sessions_of("p").unwrap().is_empty());
        assert_eq!(s.session_messages(&a.id).unwrap().len(), 2, "messages are kept after the end");
    }

    #[test]
    fn deleting_a_session_removes_every_row_keyed_by_it_and_nothing_of_another() {
        let s = tmp();
        let a = SessionRow { id: "251205-5EgR".into(), project: "p".into(), role: "nightwatch".into(), title: "Orca (p)".into(), model: "m".into(), thinking: "medium".into(), permission: "workspace-write".into(), created_at: now(), ended_at: Some(now()), gateway_token_id: None, agent_session: None, kind: "bot".into(), path: None, bot_name: Some("Orca".into()), bot_goal: None, api_token_hash: None, history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None };
        s.insert_session(&a).unwrap();
        let other = SessionRow { id: "251205-M4nT".into(), title: "Manta".into(), bot_name: None, ..a.clone() };
        s.insert_session(&other).unwrap();
        for id in [&a.id, &other.id] {
            s.insert_session_message(&SessionMessageRow { meter: None, id: 0, session_id: id.clone(), at: now(), role: "user".into(), text: "hello".into(), source: None, model: None, status: None, usage: None, turns: None, context: None, history_cap: None, history_dropped: None, attachments: None, tool_calls: None, permission: None }).unwrap();
            s.insert_session_attachment(&AttachmentRow { id: format!("{id}-p1"), session_id: id.clone(), name: "paste.png".into(), media_type: "image/png".into(), bytes: 4, created_at: now(), from: crate::attachments::PERSON.to_owned(), note: None, source: None }).unwrap();
            let sub = SubscriptionRow { id: format!("{id}-sub"), session_id: id.clone(), source: serde_json::json!({"kind": "time"}), condition: serde_json::json!({"mode": "daily"}), prompt: "look".into(), created_by: "Orca".into(), created_at: now(), expires_at: None, once: false, active: true, next_due_at: None, last_event_id: 0, open_event_ids: Vec::new(), coalesced: 0, coalesced_text: None, state: "active".into(), last_fired_at: None, looked_at: None };
            s.insert_subscription(&sub).unwrap();
            s.insert_subscription_log(&SubscriptionLogRow { id: 0, subscription_id: Some(sub.id.clone()), session_id: id.clone(), at: now(), outcome: "fired".into(), detail: None }).unwrap();
            s.add_bot_day_tokens(id, "2026-12-13", 21).unwrap();
        }
        assert!(s.delete_session(&a.id).unwrap(), "the first delete removes the row");
        assert!(!s.delete_session(&a.id).unwrap(), "a second delete finds nothing: it is not an error");
        assert!(s.session(&a.id).unwrap().is_none(), "the row is gone");
        assert!(s.session_messages(&a.id).unwrap().is_empty(), "its messages are gone");
        assert!(s.session_attachments(&a.id).unwrap().is_empty());
        assert!(s.subscriptions_of(&a.id).unwrap().is_empty());
        assert!(s.subscription_logs_of(&a.id).unwrap().is_empty());
        assert_eq!(s.bot_day_tokens(&a.id, "2026-12-13").unwrap(), 0);
        assert_eq!(s.bots(Some("p")).unwrap().iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), vec![other.id.as_str()], "the list no longer shows it; the other bot stays");
        let kept = s.session(&other.id).unwrap().unwrap();
        assert_eq!(kept.title, "Manta");
        assert_eq!(s.session_messages(&other.id).unwrap().len(), 1);
        assert_eq!(s.session_attachments(&other.id).unwrap().len(), 1);
        assert_eq!(s.subscriptions_of(&other.id).unwrap().len(), 1);
        assert_eq!(s.subscription_logs_of(&other.id).unwrap().len(), 1);
        assert_eq!(s.bot_day_tokens(&other.id, "2026-12-13").unwrap(), 21);
    }

    #[test]
    fn a_list_of_conversations_never_spends_its_limit_on_task_rounds() {
        let d = crate::test_dir("store-sessions-of-kinds");
        std::fs::create_dir_all(&d).unwrap();
        let s = Store::open(&d.join("sandbar.db")).unwrap();
        let row = |id: &str, kind: &str, created: &str| SessionRow {
            id: id.to_owned(),
            project: "p".to_owned(),
            role: "developer".to_owned(),
            title: id.to_owned(),
            model: "m".to_owned(),
            thinking: String::new(),
            permission: "workspace-write".to_owned(),
            created_at: created.to_owned(),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            api_token_hash: None,
            kind: kind.to_owned(),
            path: None,
            bot_name: None,
            bot_goal: None,
            history_window: None,
            history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        };
        for i in 0..12 {
            s.insert_session(&row(&format!("261209-tsk{i}"), "task", &format!("2026-12-09T10:{i:02}:00Z"))).unwrap();
        }
        s.insert_session(&row("261205-chat", "chat", "2026-12-05T10:00:00Z")).unwrap();
        s.insert_session(&row("261205-bot", "bot", "2026-12-05T10:01:00Z")).unwrap();
        let rail = s.sessions_of_kinds(Some("p"), &["chat", "bot"], 3).unwrap();
        let ids: Vec<&str> = rail.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["261205-bot", "261205-chat"], "a task round never takes a slot: {ids:?}");
        assert!(s.sessions_of_kinds(Some("q"), &["chat", "bot"], 3).unwrap().is_empty());
        assert!(s.sessions_of_kinds(Some("p"), &[], 3).unwrap().is_empty());
    }

    #[test]
    fn the_migration_adds_titles_to_old_session_rows_with_unique_generated_names() {
        let d = crate::test_dir("store-session-title-migration");
        std::fs::create_dir_all(&d).unwrap();
        {
            let c = Connection::open(d.join("sandbar.db")).unwrap();
            c.execute_batch(
                "CREATE TABLE session (
                    id TEXT PRIMARY KEY,
                    project TEXT NOT NULL,
                    role TEXT NOT NULL,
                    model TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    ended_at TEXT,
                    agent_session TEXT,
                    gateway_token_id TEXT,
                    api_token_hash TEXT
                );",
            ).unwrap();
            c.execute(
                "INSERT INTO session(id, project, role, model, created_at) VALUES
                    ('251130-oLd1', 'alpha', 'developer', 'm', '2025-11-30T10:00:00Z'),
                    ('251130-oLd2', 'beta', 'developer', 'm', '2025-11-30T10:01:00Z'),
                    ('251130-oLd3', 'alpha', 'developer', 'm', '2025-11-30T10:02:00Z')",
                [],
            ).unwrap();
            c.execute("UPDATE session SET ended_at = '2025-11-30T11:00:00Z' WHERE id = '251130-oLd3'", []).unwrap();
        }
        let s = Store::open(&d).unwrap();
        let rows = s.sessions(None, 10).unwrap();
        assert_eq!(rows.len(), 3);
        let titles: Vec<String> = rows.iter().map(|r| r.title.clone()).collect();
        assert!(titles.iter().all(|t| !t.trim().is_empty() && crate::names::NAMES.contains(&t.as_str())), "{titles:?}");
        assert!(rows.iter().all(|r| r.thinking == "medium"), "an old row gets today's thinking level");
        assert!(rows.iter().all(|r| r.permission == "workspace-write"), "an old row gets today's permission: the sandbox as it is");
        let unique: BTreeSet<&String> = titles.iter().collect();
        assert_eq!(unique.len(), 3, "old rows got distinct names: {titles:?}");
        assert_eq!(s.open_session_titles(None).unwrap().len(), 2, "the ended old row does not reserve a name");
        s.set_session_thinking("251130-oLd1", "high").unwrap();
        assert_eq!(s.session("251130-oLd1").unwrap().unwrap().thinking, "high");
        drop(s);
        let again = Store::open(&d).unwrap();
        let after: Vec<String> = again.sessions(None, 10).unwrap().into_iter().map(|r| r.title).collect();
        assert_eq!(after, titles, "reopening does not rename old rows");
    }
    #[test]
    fn notes_are_append_only_and_come_back_in_the_order_written() {
        let d = crate::test_dir("store-notes");
        let s = Store::open(&d).unwrap();
        let first = s.append_note("261208-n0te", "host", "Please also cover the empty case.").unwrap();
        let second = s.append_note("261208-n0te", "nightwatch", "The second sentence.").unwrap();
        assert_eq!((first.actor.as_str(), first.text.as_str()), ("host", "Please also cover the empty case."));
        assert_eq!((second.actor.as_str(), second.text.as_str()), ("nightwatch", "The second sentence."));
        assert!(first.id < second.id);
        let rows = s.notes_of("261208-n0te").unwrap();
        assert_eq!(rows.iter().map(|n| (n.actor.as_str(), n.text.as_str())).collect::<Vec<_>>(), vec![("host", "Please also cover the empty case."), ("nightwatch", "The second sentence.")]);
        assert_eq!(rows.iter().map(|n| n.at.as_str()).collect::<Vec<_>>(), vec![first.at.as_str(), second.at.as_str()]);
        assert!(s.notes_of("261208-other").unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_round_slot_counts_the_running_tasks_not_the_waiting_ones() {
        let d = crate::test_dir("store-round-slot");
        let s = Store::open(&d).unwrap();
        let put = |id: &str| {
            s.insert_task(&TaskRow {
                id: id.into(), project: "p".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()),
                created_at: now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
                spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
                workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
        };
        for id in ["t1", "t2", "t3", "t6", "t7"] {
            put(id);
        }
        s.start_activity("t6", "approval", Some(1)).unwrap();
        s.start_activity("t7", "approval", Some(1)).unwrap();
        put("t4");
        let first = s.round_slot("t4", "p", "nightwatch", 3, 1).unwrap();
        assert!(!first.started && first.running == 3, "three open tasks are running; the two at an approval wait do not count: {first:?}");
        assert!(first.reason.contains("3 running, at most 3") && first.reason.contains("1st in line"), "{}", first.reason);
        assert_eq!((first.place, first.since.is_some()), (1, true), "the row says its place and since when it waits: {first:?}");
        put("t5");
        let second = s.round_slot("t5", "p", "nightwatch", 3, 1).unwrap();
        assert!(!second.started && second.running == 3, "a waiting task is not running: {second:?}");
        assert_eq!(second.place, 2, "the queue is the wait order: t4 began waiting first: {second:?}");
        s.close_task("t1", "completed", 1).unwrap();
        let again = s.round_slot("t4", "p", "nightwatch", 3, 1).unwrap();
        assert!(again.started && again.waited && again.running == 2, "one task ended: {again:?}");
        let last = s.round_slot("t5", "p", "nightwatch", 3, 1).unwrap();
        assert!(!last.started && last.running == 3, "the fourth task now holds the slot: {last:?}");
        assert_eq!(last.place, 1, "the task ahead of it started, so it is next: {last:?}");
        let with_two_at_a_wait = s.round_slot("t4", "p", "nightwatch", 3, 1).unwrap();
        assert!(!with_two_at_a_wait.started && with_two_at_a_wait.place == 2, "a task asking again goes behind the one that has been waiting: {with_two_at_a_wait:?}");
        let head = s.round_slot("t5", "p", "nightwatch", 3, 1).unwrap();
        assert!(head.started && head.waited && head.running == 2, "two tasks at an approval wait do not count, so the head of the line takes the free slot: {head:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn four_tasks_with_a_limit_of_one_start_in_the_order_they_queued() {
        let d = crate::test_dir("store-round-slot-order");
        let s = Store::open(&d).unwrap();
        let put = |id: &str| {
            s.insert_task(&TaskRow {
                id: id.into(), project: "p".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()),
                created_at: now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
                spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
                workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
        };
        for id in ["t0", "t1", "t2", "t3"] {
            put(id);
        }
        let places: Vec<i64> = ["t1", "t2", "t3"].iter().map(|id| s.round_slot(id, "p", "nightwatch", 1, 1).unwrap().place).collect();
        assert_eq!(places, vec![1, 2, 3], "one task is running, so each new asker is behind the ones already waiting");
        let _ = s.round_slot("t1", "p", "nightwatch", 1, 1).unwrap();

        s.close_task("t0", "completed", 1).unwrap();
        let late = s.round_slot("t3", "p", "nightwatch", 1, 1).unwrap();
        assert!(!late.started, "the third in line never starts before the first: {late:?}");
        assert_eq!(late.place, 3, "{late:?}");
        assert!(!s.round_slot("t2", "p", "nightwatch", 1, 1).unwrap().started, "neither does the second");
        assert!(s.round_slot("t1", "p", "nightwatch", 1, 1).unwrap().started, "the head of the line takes the free slot");

        s.close_task("t1", "completed", 1).unwrap();
        let third = s.round_slot("t3", "p", "nightwatch", 1, 1).unwrap();
        assert!(!third.started && third.place == 2, "the third still waits for the second: {third:?}");
        assert!(s.round_slot("t2", "p", "nightwatch", 1, 1).unwrap().started, "the second in line is the next to run");
        s.close_task("t2", "completed", 1).unwrap();
        let last = s.round_slot("t3", "p", "nightwatch", 1, 1).unwrap();
        assert!(last.started && last.waited, "the third runs once the two ahead of it are done: {last:?}");
        let slots: Vec<String> = s
            .activities_of("t3")
            .unwrap()
            .into_iter()
            .filter(|a| a.kind == "slot")
            .map(|a| a.status.unwrap_or_default())
            .collect();
        assert_eq!(slots, vec!["started"], "its wait row is closed by its own start: {slots:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn queued_line(s: &Store, id: &str) -> crate::store::ActivityRow {
        s.activities_of(id).unwrap().into_iter().rev().find(|a| a.kind == "slot").unwrap()
    }

    fn nth_in_line(s: &Store, id: &str) -> String {
        s.open_slot_reason(id).unwrap().unwrap().rsplit(" · ").next().unwrap().to_owned()
    }

    #[test]
    fn a_queued_task_moved_to_the_front_starts_before_the_ones_it_passed() {
        let d = crate::test_dir("store-round-slot-front");
        let s = Store::open(&d).unwrap();
        let put = |id: &str| {
            s.insert_task(&TaskRow {
                id: id.into(), project: "p".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()),
                created_at: now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
                spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
                workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
        };
        put("t0");
        assert!(s.round_slot("t0", "p", "nightwatch", 1, 1).unwrap().started);
        for id in ["t1", "t2", "t3"] {
            put(id);
        }
        let places: Vec<i64> = ["t1", "t2"].iter().map(|id| s.round_slot(id, "p", "nightwatch", 1, 1).unwrap().place).collect();
        assert_eq!(places, vec![1, 2], "without a move the line is the wait order");
        assert!(s.move_to_front("t3", "host", 1).unwrap().is_none(), "t3 has not asked for its slot yet, so it is in no line");
        assert_eq!(s.round_slot("t3", "p", "nightwatch", 1, 1).unwrap().place, 3);
        let moved = s.move_to_front("t3", "host", 1).unwrap().expect("t3 waits in the queue");
        assert_eq!((moved.place, moved.priority), (1, 1), "{moved:?}");
        assert_eq!(moved.passed, vec!["t1", "t2"], "it passed the tasks ahead of it, not the one running");
        assert_eq!(moved.activity, queued_line(&s, "t3").id, "the move is on the task's own slot row");
        assert_eq!([nth_in_line(&s, "t3"), nth_in_line(&s, "t1"), nth_in_line(&s, "t2")], ["1st in line", "2nd in line", "3rd in line"], "the line is written again for the moved task and for the ones it passed");
        let front = |id: &str| queued_line(&s, id).result.as_ref().unwrap()["front"].clone();
        assert_eq!(front("t3"), serde_json::json!([{"by": "host", "at": front("t3")[0]["at"], "from": 3}]), "the slot row records the move and its actor");
        assert!(front("t1").is_null() && front("t2").is_null(), "the ones it passed keep their own rows as they were");
        let polled = s.round_slot("t3", "p", "nightwatch", 1, 1).unwrap();
        assert!(!polled.started && polled.place == 1, "a poll keeps the moved task first: {polled:?}");
        assert_eq!(front("t3").as_array().unwrap().len(), 1, "and keeps the record");
        s.close_task("t0", "completed", 1).unwrap();
        assert!(!s.round_slot("t1", "p", "nightwatch", 1, 1).unwrap().started, "the second in line does not start before the moved task");
        assert!(!s.round_slot("t2", "p", "nightwatch", 1, 1).unwrap().started, "neither does the third");
        let started = s.round_slot("t3", "p", "nightwatch", 1, 1).unwrap();
        assert!(started.started && started.waited, "the moved task takes the free slot: {started:?}");
        let row = queued_line(&s, "t3");
        assert_eq!((row.status.as_deref(), row.result.as_ref().unwrap()["front"][0]["by"].as_str()), (Some("started"), Some("host")), "the started row keeps the record");
        s.close_task("t3", "completed", 1).unwrap();
        assert!(s.round_slot("t1", "p", "nightwatch", 1, 1).unwrap().started, "then the second, as before the move");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_task_moved_after_another_is_the_one_in_front() {
        let d = crate::test_dir("store-round-slot-front-twice");
        let s = Store::open(&d).unwrap();
        let put = |id: &str| {
            s.insert_task(&TaskRow {
                id: id.into(), project: "p".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()),
                created_at: now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
                spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
                workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
        };
        put("t0");
        assert!(s.round_slot("t0", "p", "nightwatch", 1, 1).unwrap().started);
        for id in ["t1", "t2", "t3"] {
            put(id);
            s.round_slot(id, "p", "nightwatch", 1, 1).unwrap();
        }
        assert_eq!(s.move_to_front("t3", "host", 1).unwrap().unwrap().passed.iter().map(String::as_str).collect::<Vec<_>>(), vec!["t1", "t2"]);
        assert_eq!([nth_in_line(&s, "t3"), nth_in_line(&s, "t1"), nth_in_line(&s, "t2")], ["1st in line", "2nd in line", "3rd in line"]);
        let again = s.move_to_front("t2", "nightwatch", 1).unwrap().unwrap();
        assert_eq!((again.priority, again.passed.iter().map(String::as_str).collect::<Vec<_>>()), (2, vec!["t3", "t1"]), "the last move is the one in front");
        assert_eq!([nth_in_line(&s, "t2"), nth_in_line(&s, "t3"), nth_in_line(&s, "t1")], ["1st in line", "2nd in line", "3rd in line"]);
        assert_eq!(queued_line(&s, "t2").result.as_ref().unwrap()["front"][0]["by"], "nightwatch", "each move records its own actor");
        assert_eq!(s.move_to_front("t2", "host", 1).unwrap().unwrap().passed, Vec::<String>::new(), "moving the one in front passes nothing");
        assert_eq!(queued_line(&s, "t2").result.as_ref().unwrap()["front"].as_array().unwrap().len(), 2, "and is recorded");
        s.close_task("t0", "completed", 1).unwrap();
        assert!(!s.round_slot("t3", "p", "nightwatch", 1, 1).unwrap().started, "t3 does not start before the task moved after it");
        assert!(!s.round_slot("t1", "p", "nightwatch", 1, 1).unwrap().started, "nor does the first to have waited");
        assert!(s.round_slot("t2", "p", "nightwatch", 1, 1).unwrap().started, "the last moved runs next");
        s.close_task("t2", "completed", 1).unwrap();
        assert!(s.round_slot("t3", "p", "nightwatch", 1, 1).unwrap().started, "then the one moved before it");
        s.close_task("t3", "completed", 1).unwrap();
        assert!(s.round_slot("t1", "p", "nightwatch", 1, 1).unwrap().started, "the first to have waited runs last");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_task_not_waiting_in_a_queue_is_not_moved() {
        let d = crate::test_dir("store-round-slot-front-refused");
        let s = Store::open(&d).unwrap();
        let put = |id: &str, owner: Option<&str>| {
            s.insert_task(&TaskRow {
                id: id.into(), project: "p".into(), created_by: "host".into(), owner: owner.map(str::to_owned),
                created_at: now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
                spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
                workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
        };
        put("t0", Some("nightwatch"));
        assert!(s.move_to_front("t0", "host", 1).unwrap().is_none(), "a task that has not asked for a round is in no queue");
        assert!(s.round_slot("t0", "p", "nightwatch", 1, 1).unwrap().started);
        put("t1", Some("nightwatch"));
        put("t2", None);
        assert!(s.move_to_front("t0", "host", 1).unwrap().is_none(), "a running round is a different state");
        assert_eq!(s.round_slot("t1", "p", "nightwatch", 1, 1).unwrap().place, 1);
        s.assign_owner("t1", None, &serde_json::json!({"actor": "host"})).unwrap();
        assert!(s.start_round_slot("t1", 1).unwrap().started, "a person's round leaves the bot queue");
        assert!(s.open_slot_reason("t1").unwrap().is_none(), "so nothing says it waits for a slot");
        assert!(s.move_to_front("t1", "host", 1).unwrap().is_none(), "its released row is not an open one");
        assert!(s.move_to_front("t2", "host", 1).unwrap().is_none(), "a person's task never waits in a bot's queue");
        s.close_task("t2", "canceled", 1).unwrap();
        assert!(s.move_to_front("t2", "host", 1).unwrap().is_none(), "a closed task is in no queue");
        assert!(s.move_to_front("261222-n0ne", "host", 1).unwrap_err().to_string().contains("not found"));
        assert!(s.activities_of("t0").unwrap().iter().all(|a| a.result.as_ref().is_none_or(|r| r.get("front").is_none())), "a refusal writes nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_person_started_round_creates_a_slot_row_like_a_workflow_started_one() {
        let d = crate::test_dir("store-round-slot-person");
        let s = Store::open(&d).unwrap();
        let put = |id: &str, owner: Option<&str>| {
            s.insert_task(&TaskRow {
                id: id.into(), project: "p".into(), created_by: "host".into(), owner: owner.map(str::to_owned),
                created_at: now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
                spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
                workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
        };
        put("t1", Some("nightwatch"));
        put("t2", None);
        let bot = s.round_slot("t1", "p", "nightwatch", 3, 1).unwrap();
        let person = s.start_round_slot("t2", 1).unwrap();
        assert!(bot.started && person.started, "both rounds run at once: {bot:?} {person:?}");
        let rows = |id: &str| s.activities_of(id).unwrap().into_iter().filter(|a| a.kind == "slot").collect::<Vec<_>>();
        let bot_row = rows("t1");
        let person_row = rows("t2");
        assert_eq!(bot_row.len(), 1, "a round that runs takes a slot: {bot_row:?}");
        assert_eq!(person_row.len(), 1, "and so does a person's round: {person_row:?}");
        assert_eq!((bot_row[0].status.as_deref(), person_row[0].status.as_deref()), (Some("started"), Some("started")), "both say them started, neither waits");
        assert_eq!((bot_row[0].round, person_row[0].round), (Some(1), Some(1)));
        assert_eq!(bot_row[0].result.as_ref().and_then(|r| r.get("running")).and_then(Value::as_i64), Some(0));
        assert!(s.open_slot_reason("t1").unwrap().is_none() && s.open_slot_reason("t2").unwrap().is_none(), "a started round is not in the queue");
        assert_eq!(s.running_tasks_of("p", "nightwatch").unwrap(), 1, "the started round is the bot's one running task");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_person_started_round_gives_up_the_queue_place_a_bot_left() {
        let d = crate::test_dir("store-round-slot-takeback");
        let s = Store::open(&d).unwrap();
        let put = |id: &str, owner: Option<&str>| {
            s.insert_task(&TaskRow {
                id: id.into(), project: "p".into(), created_by: owner.unwrap_or("host").into(), owner: owner.map(str::to_owned),
                created_at: now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
                spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
                workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
        };
        put("t0", Some("nightwatch"));
        assert!(s.round_slot("t0", "p", "nightwatch", 1, 1).unwrap().started);
        put("t1", None);
        s.assign_owner("t1", Some("nightwatch"), &serde_json::json!({"actor": "host"})).unwrap();
        let queued = s.round_slot("t1", "p", "nightwatch", 1, 1).unwrap();
        assert!(!queued.started, "{queued:?}");
        assert_eq!(s.open_slot_reason("t1").unwrap().as_deref(), Some(queued.reason.as_str()), "the queued ticket says why it waits");
        s.assign_owner("t1", None, &serde_json::json!({"actor": "host"})).unwrap();
        let person = s.start_round_slot("t1", 1).unwrap();
        assert!(person.started, "{person:?}");
        assert!(s.open_slot_reason("t1").unwrap().is_none(), "a person's round leaves the bot queue, so nothing says it waits for a slot");
        let rows = s.activities_of("t1").unwrap().into_iter().filter(|a| a.kind == "slot").collect::<Vec<_>>();
        assert_eq!(rows.len(), 2, "the bot's place and the person's round: {rows:?}");
        assert_eq!((rows[0].status.as_deref(), rows[0].reason.is_some()), (Some("released"), true), "the old place says it was given up: {rows:?}");
        assert_eq!(rows[1].status.as_deref(), Some("started"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_task_at_an_approval_wait_does_not_count_toward_the_limit() {
        let d = crate::test_dir("store-round-slot-approval");
        let s = Store::open(&d).unwrap();
        let put = |id: &str| {
            s.insert_task(&TaskRow {
                id: id.into(), project: "p".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()),
                created_at: now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
                spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
                workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
        };
        for id in ["t1", "t2", "t3", "t4"] {
            put(id);
        }
        s.start_activity("t2", "approval", Some(1)).unwrap();
        s.start_activity("t3", "approval", Some(1)).unwrap();
        let slot = s.round_slot("t4", "p", "nightwatch", 3, 1).unwrap();
        assert!(slot.started && slot.running == 1, "two waiting for a person and one running let the fourth start: {slot:?}");
        let _ = std::fs::remove_dir_all(&d);
    }


    #[test]
    fn two_reads_finish_while_the_writer_lock_is_held() {
        let d = crate::test_dir("store-reads-during-write");
        let s = Store::open(&d).unwrap();
        s.insert_task(&TaskRow {
            id: "261209-rEaD".into(), project: "p".into(), created_by: "host".into(), owner: None,
            created_at: now(), tags: serde_json::json!([]), title: "t".into(), desc: String::new(),
            spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
            workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let writer = s.clone();
        let holding = std::thread::spawn(move || {
            let guard = writer.lock_writer();
            held_tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
            drop(guard);
        });
        held_rx.recv().unwrap();
        let started = std::time::Instant::now();
        let readers: Vec<_> = (0..2).map(|i| {
            let store = s.clone();
            std::thread::spawn(move || {
                let t0 = std::time::Instant::now();
                let rows = store.tasks(None, None, 10).unwrap();
                (i, rows.len(), t0.elapsed())
            })
        }).collect();
        let results: Vec<_> = readers.into_iter().map(|r| r.join().unwrap()).collect();
        let total = started.elapsed();
        holding.join().unwrap();
        for (i, n, elapsed) in &results {
            assert_eq!(*n, 1, "reader {i} sees the task");
            assert!(*elapsed < std::time::Duration::from_millis(250), "reader {i} waited {elapsed:?} on the writer's lock");
        }
        assert!(total < std::time::Duration::from_millis(400), "both reads finished before the writer let go: {total:?}");
        assert_eq!(s.runtime_thread_calls(), 0, "the plain reads ran on their own threads, not the runtime");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_wal_reader_sees_the_write_the_writer_connection_committed() {
        let d = crate::test_dir("store-wal-reader");
        let s = Store::open(&d).unwrap();
        s.upsert_project("alpha", "/w/alpha").unwrap();
        let raw = Connection::open(d.join("sandbar.db")).unwrap();
        let mode: String = raw.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
        let first: i64 = raw.query_row("SELECT COUNT(*) FROM project", [], |r| r.get(0)).unwrap();
        assert_eq!(first, 1);
        s.upsert_project("beta", "/w/beta").unwrap();
        let second: i64 = raw.query_row("SELECT COUNT(*) FROM project", [], |r| r.get(0)).unwrap();
        assert_eq!(second, 2);
        assert_eq!(s.projects().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rework_round_slots_take_priority_over_new_rounds_while_front_and_cap_hold() {
        let d = crate::test_dir("store-rework-priority");
        let s = Store::open(&d).unwrap();
        let put = |id: &str| {
            s.insert_task(&TaskRow {
                id: id.into(), project: "p".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()),
                created_at: now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
                spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
                workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: now(), interrupts: 0, bases: serde_json::json!({}),
            }).unwrap();
        };
        put("occ");
        assert!(s.round_slot("occ", "p", "nightwatch", 1, 1).unwrap().started, "occ holds the single cap slot");
        put("new1");
        assert_eq!(s.round_slot("new1", "p", "nightwatch", 1, 1).unwrap().place, 1);
        put("new2");
        assert_eq!(s.round_slot("new2", "p", "nightwatch", 1, 1).unwrap().place, 2);
        put("r1");
        assert_eq!(s.round_slot("r1", "p", "nightwatch", 1, 2).unwrap().place, 1, "round-2 rework queues ahead of earlier first-round tickets");
        put("r2");
        assert_eq!(s.round_slot("r2", "p", "nightwatch", 1, 2).unwrap().place, 2, "FIFO inside the rework tier");
        let polled = s.round_slot("new1", "p", "nightwatch", 1, 1).unwrap();
        assert_eq!(polled.place, 3, "new1 stays behind both rework rounds");
        assert!(polled.reason.contains("3rd in line") && polled.reason.contains("1 running, at most 1"), "accurate waiting reason: {}", polled.reason);
        assert_eq!(s.round_slot("r1", "p", "nightwatch", 1, 2).unwrap().place, 1, "re-polling a rework row is idempotent");
        assert_eq!(s.round_slot("r2", "p", "nightwatch", 1, 1).unwrap().place, 2, "an already-queued row keeps its round-2 place");

        let moved = s.move_to_front("new2", "host", 1).unwrap().unwrap();
        assert_eq!(moved.place, 1, "person front still wins over rework priority");
        assert_eq!(s.round_slot("r1", "p", "nightwatch", 1, 2).unwrap().place, 2, "fronted new2 is ahead of rework r1");
        assert_eq!(s.round_slot("r2", "p", "nightwatch", 1, 2).unwrap().place, 3);
        assert_eq!(s.round_slot("new1", "p", "nightwatch", 1, 1).unwrap().place, 4);

        s.close_task("occ", "completed", 1).unwrap();
        assert!(!s.round_slot("r1", "p", "nightwatch", 1, 2).unwrap().started, "new2 holds the front and the cap");
        assert!(s.round_slot("new2", "p", "nightwatch", 1, 1).unwrap().started, "the fronted task takes the freed slot");
        assert!(!s.round_slot("r1", "p", "nightwatch", 1, 2).unwrap().started, "the cap still holds with new2 running");
        let _ = std::fs::remove_dir_all(&d);
    }
