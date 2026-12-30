    use super::*;

    #[tokio::test]
    async fn a_bots_work_counts_the_commits_ahead_and_behind_each_repository() {
        let f = round_fixture("api-bot-work-distance");
        a_bot_session(&f.store, "demo", "nightwatch", "261208-b0t1");
        a_branch(&f, "bot/nightwatch", &[("bot.txt", "the bot's work\n")], "ticket 261208-abcD: the first");
        a_branch(&f, "bot/nightwatch", &[("more.txt", "more\n")], "ticket 261208-defE: the second");
        a_branch(&f, "main", &[("main.txt", "main moved\n")], "ticket 261208-mAnM: main moved on");
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let work = bot_work(&state, "demo", "nightwatch").await;
        assert_eq!(work["repos"], json!([{"repo": "app", "ahead": 2, "behind": 1}]), "{work}");
        assert_eq!(work["uncommitted"], 0, "{work}");
        let row = f.store.blocking().bot_by_name("demo", "nightwatch").await.unwrap().unwrap();
        assert_eq!(bot_view_with_work(&state, &row).await["work"], work, "the bot row carries the same work");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn one_work_computation_per_project_serves_every_bot_of_that_project() {
        let f = round_fixture("api-bot-work-shared");
        a_bot_session(&f.store, "demo", "nightwatch", "261209-b0t7");
        a_bot_session(&f.store, "demo", "watcher", "261209-b0t8");
        a_branch(&f, "bot/nightwatch", &[("bot.txt", "the bot's work\n")], "ticket 261209-abcD: the first");
        a_branch(&f, "bot/watcher", &[("one.txt", "one\n")], "ticket 261209-defE: the first");
        a_branch(&f, "bot/watcher", &[("two.txt", "two\n")], "ticket 261209-gHiJ: the second");
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let night = bot_work(&state, "demo", "nightwatch").await;
        let watch = bot_work(&state, "demo", "watcher").await;
        assert_eq!(night["repos"], json!([{"repo": "app", "ahead": 1, "behind": 0}]), "{night}");
        assert_eq!(watch["repos"], json!([{"repo": "app", "ahead": 2, "behind": 0}]), "{watch}");
        assert_eq!(state.work_cache.lock().unwrap().shared.len(), 1, "the two bots share one computation of the project's git and store state");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bots_work_lists_the_tasks_over_main_by_title_newest_first_and_marks_a_red_landing() {
        let f = round_fixture("api-bot-work-tasks");
        a_bot_session(&f.store, "demo", "nightwatch", "261208-b0t6");
        let base = crate::project::git(&f.repo, &["rev-parse", "HEAD"]).unwrap();
        let old = a_branch(&f, "bot/nightwatch", &[("old.txt", "old\n")], "ticket 261208-oLd1: the first");
        let new = a_branch(&f, "bot/nightwatch", &[("new.txt", "new\n")], "ticket 261208-nEw1: the second");
        let mut old_task = an_owner_task("261208-oLd1", Some("nightwatch"), Some("completed"), "quickdev");
        old_task.title = "Fold a finished turn's step trace into one row".into();
        old_task.worktrees = json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": base.clone(), "commit": old.clone()}]);
        f.store.blocking().insert_task(&old_task).await.unwrap();
        let mut new_task = an_owner_task("261208-nEw1", Some("nightwatch"), Some("completed"), "quickdev");
        new_task.title = "Disk: worktree build output pruned".into();
        new_task.worktrees = json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": base.clone(), "commit": new}]);
        f.store.blocking().insert_task(&new_task).await.unwrap();
        let mut gone = an_owner_task("261208-gOnE", Some("nightwatch"), Some("completed"), "quickdev");
        gone.worktrees = json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": base, "commit": "deadbeef"}]);
        f.store.blocking().insert_task(&gone).await.unwrap();
        let act = f.store.blocking().start_activity("261208-oLd1", "land", Some(1)).await.unwrap();
        f.store.blocking().finish_land_activity(act, 0.1, "red", Some("landed with the red re-verification on its receipt: control-tests: test_a")).await.unwrap();
        f.store
            .set_activity_result(act, &json!({"kind": "land", "status": "red", "repo": "app", "commit": old, "branch": "bot/nightwatch", "reds": ["control-tests: test_a"]}))
            .unwrap();
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let work = bot_work(&state, "demo", "nightwatch").await;
        assert_eq!(work["repos"], json!([{"repo": "app", "ahead": 2, "behind": 0}]), "{work}");
        assert_eq!(
            work["tasks"],
            json!([
                {"id": "261208-nEw1", "title": "Disk: worktree build output pruned", "red": false},
                {"id": "261208-oLd1", "title": "Fold a finished turn's step trace into one row", "red": true},
            ]),
            "the tasks over main, newest first, with a red landing marked: {work}"
        );
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_repository_that_cannot_be_read_is_left_out_of_the_work_without_failing_it() {
        let f = round_fixture("api-bot-work-missing");
        a_bot_session(&f.store, "demo", "nightwatch", "261208-b0t2");
        a_branch(&f, "bot/nightwatch", &[("bot.txt", "the bot's work\n")], "ticket 261208-abcD: the bot's work");
        let declaration = std::fs::read_to_string(f.repo.join("sandbar.project")).unwrap();
        std::fs::write(f.repo.join("sandbar.project"), format!("{declaration}\n[[repositories]]\nid = \"missing\"\nbranch = \"main\"\nmode = \"fast-forward\"\n")).unwrap();
        crate::project::git(&f.repo, &["add", "-A"]).unwrap();
        crate::project::git(&f.repo, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "declare a missing repository"]).unwrap();
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let work = bot_work(&state, "demo", "nightwatch").await;
        assert_eq!(work["repos"], json!([{"repo": "app", "ahead": 1, "behind": 1}]), "only the repository that can be read is listed: {work}");
        assert_eq!(work["uncommitted"], 0, "the missing checkout is not a dirty one either: {work}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn uncommitted_work_in_a_task_worktree_names_the_task_that_holds_it() {
        let f = round_fixture("api-bot-work-uncommitted");
        a_bot_session(&f.store, "demo", "nightwatch", "261208-b0t3");
        let task = "261208-dIrT";
        let base = crate::project::git(&f.repo, &["rev-parse", "HEAD"]).unwrap();
        let wt = crate::types::task_worktree_dir(&f.repo.parent().unwrap().join(".sandbar/runs").join(task), task, "app");
        crate::worktrees::create(&f.repo, &wt, &base).unwrap();
        std::fs::write(wt.join("draft.txt"), "not committed\n").unwrap();
        let mut row = an_owner_task(task, Some("nightwatch"), None, "quickdev");
        row.worktrees = json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": base, "commit": null}]);
        f.store.blocking().insert_task(&row).await.unwrap();
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let work = bot_work(&state, "demo", "nightwatch").await;
        assert_eq!(work["uncommitted"], 1, "{work}");
        assert_eq!(work["uncommitted_task"], task, "the card names the task whose worktree holds the work: {work}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_with_nothing_ahead_has_no_commits_to_show() {
        let f = round_fixture("api-bot-work-level");
        a_bot_session(&f.store, "demo", "nightwatch", "261208-b0t4");
        let base = crate::project::git(&f.repo, &["rev-parse", "HEAD"]).unwrap();
        crate::project::git(&f.repo, &["branch", "bot/nightwatch", &base]).unwrap();
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let work = bot_work(&state, "demo", "nightwatch").await;
        assert_eq!(work["repos"], json!([{"repo": "app", "ahead": 0, "behind": 0}]), "{work}");
        assert_eq!(work["uncommitted"], 0, "{work}");
        assert_eq!(work["tasks"], json!([]), "nothing ahead answers no task: {work}");
        let parsed: sandbar_ui_core::model::BotWork = serde_json::from_value(work).unwrap();
        let badge = sandbar_ui_core::bot::work_badge("nightwatch", Some(&parsed)).expect("a bot with nothing ahead still says so on hover");
        assert_eq!(badge.total, 0);
        assert_eq!(badge.line, "bot/nightwatch", "the row draws the branch with no lead");
        assert_eq!(badge.tip[0], sandbar_ui_core::strings::t("bot.work.no_tasks"), "the card says there is nothing ahead, in one line: {badge:?}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn the_work_cache_is_not_consulted_past_its_window() {
        let f = round_fixture("api-bot-work-cache");
        a_bot_session(&f.store, "demo", "nightwatch", "261208-b0t5");
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let t0 = std::time::Instant::now();
        let first = bot_work_value(&state, "demo", "nightwatch", t0).await;
        assert_eq!(first["repos"], json!([{"repo": "app", "ahead": 0, "behind": 0}]), "no branch yet: nothing ahead: {first}");
        a_branch(&f, "bot/nightwatch", &[("bot.txt", "the bot's work\n")], "ticket 261208-abcD: the bot's work");
        let inside = bot_work_value(&state, "demo", "nightwatch", t0 + Duration::from_secs(5)).await;
        assert_eq!(inside, first, "the answer inside the window is the cached one");
        let outside = bot_work_value(&state, "demo", "nightwatch", t0 + BOT_WORK_TTL + Duration::from_secs(1)).await;
        assert_eq!(outside["repos"], json!([{"repo": "app", "ahead": 1, "behind": 0}]), "past the window the branch is read again: {outside}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_merge_ticket_view_names_its_fix_tasks_its_distance_from_main_and_its_reds() {
        let f = round_fixture("api-merge-view");
        let base = crate::project::git(&f.repo, &["rev-parse", "HEAD"]).unwrap();
        crate::project::git(&f.repo, &["branch", "bot/nightwatch", &base]).unwrap();
        a_branch(&f, "bot/nightwatch", &[("bot.txt", "the bot's work\n")], "ticket 261206-abcD: the first");
        a_branch(&f, "bot/nightwatch", &[("more.txt", "more\n")], "ticket 261206-defE: the second");
        a_branch(&f, "main", &[("main.txt", "main moved\n")], "ticket 261206-mAnM: main moved on");
        let ticket = TaskRow {
            id: "261207-mErG".into(), project: "demo".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()), created_at: crate::store::now(),
            tags: json!(["merge", "merge-fix"]), title: "merge bot/nightwatch".into(), desc: "d".into(), spec_files: json!([]), model_overrides: Value::Null,
            workflow: crate::types::MERGE_WORKFLOW_NAME.into(), workflow_id: Some("task-261207-mErG".into()),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null, "merge_source": "bot/nightwatch", "worktree": f.wt}]),
            rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        f.store.blocking().insert_task(&ticket).await.unwrap();
        let fix = TaskRow {
            title: "fix bot/nightwatch for merge 261207-mErG: tests".into(),
            worktrees: json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": base, "commit": null, "worktree": f.wt}]),
            ..an_owner_task("261207-fixT", Some("nightwatch"), None, "quickdev")
        };
        f.store.blocking().insert_task(&fix).await.unwrap();
        for (kind, status, result) in [
            ("agent", Some("done"), json!({"status": "done", "commit": "c1", "report": {}})),
            ("verify:tests", Some("red"), json!({"verdict": "red", "reds": ["tests: a failing test"]})),
            ("approval", None, Value::Null),
        ] {
            let act = f.store.blocking().start_activity("261207-fixT", kind, Some(1)).await.unwrap();
            if let Some(status) = status {
                f.store.blocking().finish_activity(act, 0.1, status, None, None).await.unwrap();
            }
            if !result.is_null() {
                f.store.blocking().set_activity_result(act, &result).await.unwrap();
            }
        }
        let open = f.store.blocking().activities_of("261207-fixT").await.unwrap().into_iter().find(|a| a.kind == "approval").unwrap();
        f.store.blocking().set_activity_reason(open.id, Some("verification still red after 5 rounds: tests: red (a failing test)")).await.unwrap();
        let opened = f.store.blocking().start_activity("261207-mErG", "fix", Some(1)).await.unwrap();
        f.store.blocking().finish_activity(opened, 0.1, "opened", None, None).await.unwrap();
        f.store
            .set_activity_result(opened, &json!({"kind": "fix", "task": "261207-fixT", "title": "fix bot/nightwatch for merge 261207-mErG: tests", "reds": ["tests: a failing test"], "owner": "nightwatch", "workflow_id": "task-261207-fixT"}))
            .unwrap();
        let failed = f.store.blocking().start_activity("261207-mErG", "fix", Some(2)).await.unwrap();
        f.store.blocking().finish_activity(failed, 0.1, "error", None, None).await.unwrap();
        f.store.blocking().set_activity_reason(failed, Some("the fix task for the red candidate could not be opened: project \"demo\" declares no quickdev workflow")).await.unwrap();

        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let v = merge_view(&state, &ticket).await;
        assert_eq!((v["branch"].as_str(), v["target"].as_str(), v["id"].as_str(), v["owner"].as_str()), (Some("bot/nightwatch"), Some("main"), Some("261207-mErG"), Some("nightwatch")), "{v}");
        assert_eq!(v["commits"].as_array().unwrap().len(), 2, "the commits it would bring: {}", v["commits"]);
        assert_eq!(v["distance"], json!([{"repo": "app", "target": "main", "source": "bot/nightwatch", "ahead": 2, "behind": 1}]), "ahead/behind, read from the branches: {}", v["distance"]);
        let fixes = v["fix_tasks"].as_array().unwrap();
        assert_eq!(fixes.len(), 1, "one fix task was opened; the row that could not open one is no task: {fixes:?}");
        assert_eq!(
            (fixes[0]["task"].as_str(), fixes[0]["title"].as_str(), fixes[0]["owner"].as_str(), fixes[0]["opened_by"].as_str()),
            (Some("261207-fixT"), Some("fix bot/nightwatch for merge 261207-mErG: tests"), Some("nightwatch"), Some("nightwatch")),
            "{fixes:?}"
        );
        assert_eq!(fixes[0]["reds"], json!(["tests: a failing test"]), "the rows it was opened for travel with it");
        assert_eq!(fixes[0]["state"], "running", "where it stands: {}", fixes[0]);
        assert_eq!(fixes[0]["waiting_for"], "approval", "it waits: the bot is woken for it and answers it as any task of its own: {}", fixes[0]);
        assert!(fixes[0]["reason"].as_str().unwrap().contains("verification still red after 5 rounds"), "{}", fixes[0]);
        assert!(v["reds"].is_null() || v["reds"] == json!([]), "no run answered: the ledger has no red of the ticket's own: {}", v["reds"]);
        assert_eq!(v["owner_line"], "owner nightwatch (approve: a person)", "who keeps it, who approves it: {}", v["owner_line"]);

        f.store.blocking().assign_owner("261207-mErG", None, &json!({"actor": "host", "from": "nightwatch", "to": null, "line": "you took this back from nightwatch"})).await.unwrap();
        let handed = f.store.blocking().task("261207-mErG").await.unwrap().unwrap();
        let v = merge_view(&state, &handed).await;
        assert_eq!((v["owner_line"].clone(), v["branch"].as_str()), (json!("owner a person (approve: a person)"), Some("bot/nightwatch")), "taken by a person, it is still the ticket for the bot's branch: {v}");
        let fixes = v["fix_tasks"].as_array().unwrap();
        assert_eq!((fixes[0]["opened_by"].as_str(), fixes[0]["owner"].as_str()), (Some("nightwatch"), Some("nightwatch")), "the fix task was opened by the bot, and stays the bot's own: a ticket's new keeper rewrites neither: {fixes:?}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_rebase_finished_on_something_that_is_no_merge_ticket_tells_no_run_and_a_ticket_without_one_is_said() {
        let f = round_fixture("api-merge-resolved");
        let resolved = RebaseResolved { outcome: "rebased".into(), repos: Vec::new() };
        let state = a_quiet_api_state(&f.d, f.store.clone()).await;
        let r = merge_rebase_resolved(&state, "261207-nOnE", &resolved).await.unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::NOT_FOUND, "task-not-found"), "{}", r.message);
        f.store.blocking().insert_task(&an_owner_task("261207-tskT", Some("nightwatch"), None, "quickdev")).await.unwrap();
        assert!(merge_rebase_resolved(&state, "261207-tskT", &resolved).await.is_ok(), "an ordinary task's landing reads the worktree itself: nothing to tell, nothing refused");
        let mut ticket = merge_ticket_row("261207-mErG");
        ticket.workflow_id = None;
        f.store.blocking().insert_task(&ticket).await.unwrap();
        let r = merge_rebase_resolved(&state, "261207-mErG", &resolved).await.unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::CONFLICT, "task-not-started"), "{}", r.message);
        assert!(r.message.contains("merge ticket 261207-mErG has no workflow yet, so its rebase cannot be told"), "{}", r.message);
        assert!(state.events.after(0).is_empty(), "nothing was told, so nothing was recorded");
        let _ = std::fs::remove_dir_all(&f.d);
    }
