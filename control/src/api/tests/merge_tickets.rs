    use super::*;

    #[test]
    fn open_merge_ticket_is_refused_by_name_for_another_bot_s_branch_nothing_ahead_or_an_open_ticket_and_never_for_a_running_task() {
        let f = round_fixture("api-open-merge-plan");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let loaded = crate::project::load_workspace(&ws).unwrap();
        a_bot_session(&f.store, "demo", "nightwatch", "261207-b0t1");
        a_bot_session(&f.store, "demo", "watcher", "261207-b0t2");
        let plan = |bot: &str, branch: &str| open_merge_ticket_plan(&f.store, &loaded, bot, branch);
        for (bot, branch) in [("nightwatch", "bot/watcher"), ("nightwatch", "main")] {
            let r = plan(bot, branch).unwrap_err();
            assert_eq!((r.status, r.code), (StatusCode::FORBIDDEN, "merge-ticket-not-your-branch"), "{}", r.message);
            assert!(r.message.contains(&format!("branch {branch:?} is not its own (bot/nightwatch); a bot opens a merge ticket for its own branch only")), "{}", r.message);
        }
        assert!(plan("nightwatch", "bot/nightwatch").is_ok(), "no branch yet: the creation is the one that names it (no-bot-branch)");
        crate::project::git(&f.repo, &["branch", "bot/nightwatch", "main"]).unwrap();
        let r = plan("nightwatch", "bot/nightwatch").unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::CONFLICT, "merge-nothing-ahead"), "{}", r.message);
        assert!(r.message.contains("bot/nightwatch has nothing the project's branch lacks; there is nothing to merge"), "{}", r.message);
        assert!(!branch_is_ahead(&f.repo, "main", "bot/nightwatch").unwrap());

        let bot = a_branch(&f, "bot/nightwatch", &[("bot.txt", "the bot's work\n")], "ticket 261206-abcD: the bot's work");
        assert!(branch_is_ahead(&f.repo, "main", "bot/nightwatch").unwrap(), "the branch is ahead of main");
        assert!(!branch_is_ahead(&f.repo, "bot/nightwatch", "main").unwrap(), "and main is not ahead of it");
        assert_ne!(bot, crate::project::git(&f.repo, &["rev-parse", "main"]).unwrap());
        assert!(plan("nightwatch", "bot/nightwatch").is_ok(), "ahead and no ticket: the bot may open it");

        let on_branch = |id: &str, owner: Option<&str>, close: Option<&str>, workflow: &str, merge_source: Option<&str>| TaskRow {
            worktrees: json!([{"repo": "app", "branch": if workflow == crate::types::MERGE_WORKFLOW_NAME { "main".to_owned() } else { crate::types::bot_branch(owner.unwrap_or("nightwatch")) }, "base_commit": "b", "commit": null, "merge_source": merge_source}]),
            ..an_owner_task(id, owner, close, workflow)
        };
        let running = on_branch("261207-runT", Some("nightwatch"), None, "quickdev", None);
        f.store.insert_task(&running).unwrap();
        assert!(plan("nightwatch", "bot/nightwatch").is_ok(), "a task of the bot still running on the branch does not refuse the ticket: the ticket pins the candidate it verifies and that task's landing waits for the ticket (261213-ti3X)");
        let act = f.store.start_activity("261207-runT", "approval", Some(1)).unwrap();
        f.store.set_activity_reason(act, Some("awaiting ruling; approve lands it")).unwrap();
        assert!(plan("nightwatch", "bot/nightwatch").is_ok(), "nor one that waits");
        f.store.finish_activity(act, 0.0, "approved", None, None).unwrap();
        assert!(plan("nightwatch", "bot/nightwatch").is_ok(), "nor one that goes on");
        let act = f.store.start_activity("261207-runT", "approval", Some(1)).unwrap();
        for (id, owner, close, workflow, source) in [
            ("261207-mrgD", Some("nightwatch"), Some("canceled"), crate::types::MERGE_WORKFLOW_NAME, Some("bot/nightwatch")),
            ("261207-mrgE", Some("nightwatch"), None, crate::types::MERGE_WORKFLOW_NAME, Some("bot/watcher")),
            ("261207-tskF", Some("nightwatch"), None, "quickdev", Some("bot/nightwatch")),
        ] {
            f.store.insert_task(&on_branch(id, owner, close, workflow, source)).unwrap();
            if workflow == "quickdev" {
                let act = f.store.start_activity(id, "approval", Some(1)).unwrap();
                f.store.set_activity_reason(act, Some("awaiting ruling")).unwrap();
            }
            assert!(plan("nightwatch", "bot/nightwatch").is_ok(), "{id}: a closed ticket, a ticket for another branch or an ordinary task that names the branch does not block: {:?}", plan("nightwatch", "bot/nightwatch").unwrap_err().message);
        }
        for (id, owner) in [("261207-mrgA", Some("nightwatch")), ("261207-mrgB", None), ("261207-mrgC", Some("watcher"))] {
            f.store.insert_task(&on_branch(id, owner, None, crate::types::MERGE_WORKFLOW_NAME, Some("bot/nightwatch"))).unwrap();
            let r = plan("nightwatch", "bot/nightwatch").unwrap_err();
            assert_eq!((r.status, r.code), (StatusCode::CONFLICT, "merge-ticket-open"), "{id}: {}", r.message);
            assert!(r.message.contains(&format!("merge ticket {id} is already open for bot/nightwatch; a person decides that one")), "{id}: the newest open ticket for the branch is the one named: {}", r.message);
        }
        let _ = f.store.finish_activity(act, 0.0, "approved", None, None);
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn a_landing_on_a_branch_with_an_open_merge_ticket_waits_for_the_ticket_except_the_ticket_s_own_fix_task() {
        let f = round_fixture("api-merge-landing-wait");
        let row = |id: &str, repo: &str, branch: &str, owner: Option<&str>, close: Option<&str>, workflow: &str, merge_source: Option<&str>| TaskRow {
            worktrees: json!([{"repo": repo, "branch": branch, "base_commit": "b", "commit": null, "merge_source": merge_source, "merge_source_commit": "ca5d1da7e"}]),
            ..an_owner_task(id, owner, close, workflow)
        };
        let waiting = |id: &str| crate::activities::merge::merge_ticket_wait_of(&f.store, id);
        let quickdev = "quickdev";
        let merge = crate::types::MERGE_WORKFLOW_NAME;
        let waiting_task = row("261213-waiT", "app", "bot/nightwatch", Some("nightwatch"), None, quickdev, None);
        f.store.insert_task(&waiting_task).unwrap();
        assert!(waiting("261213-waiT").is_none(), "no ticket for the branch: the landing goes on");
        assert!(waiting("261213-n0nE").is_none(), "a task that is not there waits for nothing");

        f.store.insert_task(&row("261213-mErG", "app", "main", Some("nightwatch"), None, merge, Some("bot/nightwatch"))).unwrap();
        let w = waiting("261213-waiT").expect("the open ticket holds the landing");
        assert_eq!((w.tickets.clone(), w.branch.as_str()), (vec!["261213-mErG".to_owned()], "bot/nightwatch"), "{w:?}");
        assert_eq!(
            w.reason,
            "merge ticket 261213-mErG for bot/nightwatch is open: a landing on the branch now would move the candidate it verifies, so this task lands once the ticket is approved or closed"
        );

        f.store.insert_task(&row("261213-fix1", "app", "bot/nightwatch", Some("nightwatch"), None, quickdev, None)).unwrap();
        assert_eq!(waiting("261213-fix1").map(|w| w.tickets), Some(vec!["261213-mErG".to_owned()]), "until the ticket opens it as its fix task, a task on the branch waits like any other");
        let act = f.store.start_activity("261213-mErG", "fix", Some(1)).unwrap();
        f.store.finish_activity(act, 0.0, "opened", None, None).unwrap();
        f.store.set_activity_result(act, &json!({"kind": "fix", "task": "261213-fix1", "reds": ["control-tests: a_red"]})).unwrap();
        assert!(waiting("261213-fix1").is_none(), "the ticket's own fix task lands while the ticket is open: the ticket is waiting for that landing");
        assert_eq!(waiting("261213-waiT").map(|w| w.tickets), Some(vec!["261213-mErG".to_owned()]), "and every other task on the branch still waits");

        for (id, repo, branch, workflow, merge_source, why) in [
            ("261213-maiN", "app", "main", quickdev, None, "a landing on the project's branch is no landing on the ticket's source"),
            ("261213-othR", "app", "bot/watcher", quickdev, None, "another bot's branch has no ticket"),
            ("261213-libR", "lib", "bot/nightwatch", quickdev, None, "a repository the ticket does not cover: its landing moves no candidate of the ticket's"),
        ] {
            f.store.insert_task(&row(id, repo, branch, Some("nightwatch"), None, workflow, merge_source)).unwrap();
            assert!(waiting(id).is_none(), "{why}");
        }
        assert!(waiting("261213-mErG").is_none(), "a merge ticket never waits for itself");
        for (id, close) in [("261213-mrgD", "completed"), ("261213-mrgE", "canceled")] {
            f.store.insert_task(&row(id, "app", "main", Some("nightwatch"), Some(close), merge, Some("bot/nightwatch"))).unwrap();
            assert!(waiting(id).is_none(), "a decided ticket ({close}) holds no landing");
        }

        f.store.insert_task(&row("261213-mrg2", "app", "main", None, None, merge, Some("bot/nightwatch"))).unwrap();
        let both = waiting("261213-waiT").expect("two open tickets for the branch");
        assert_eq!(both.tickets, vec!["261213-mrg2".to_owned(), "261213-mErG".to_owned()], "the newest first, as the store lists them");
        assert!(both.reason.starts_with("merge tickets 261213-mrg2, 261213-mErG for bot/nightwatch is open: a landing on the branch now would move the candidate it verifies, so this task lands once the ticket is approved or closed"), "{}", both.reason);
        assert!(waiting("261213-fix1").is_some_and(|w| w.tickets == vec!["261213-mrg2"]), "the fix task of one ticket is not the other's: it waits for the ticket that did not open it");
        assert!(f.store.close_task("261213-mrg2", "canceled", 1).unwrap(), "a person decides the second ticket");
        assert_eq!(waiting("261213-waiT").map(|w| w.tickets), Some(vec!["261213-mErG".to_owned()]), "and the landing waits for the one still open");
        assert!(f.store.close_task("261213-mErG", "completed", 1).unwrap(), "the approval lands the candidate and closes the ticket");
        assert!(waiting("261213-waiT").is_none() && waiting("261213-fix1").is_none(), "with no ticket open the landings go on");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn a_landing_waits_for_an_open_merge_ticket_on_its_branch_in_every_state_of_the_ticket_verifying_and_awaiting_approval_alike_and_goes_on_once_the_ticket_is_decided() {
        let f = round_fixture("api-merge-landing-wait-states");
        let waiting = |task: &str| crate::activities::merge::merge_ticket_wait_of(&f.store, task);
        f.store.insert_task(&TaskRow {
            worktrees: json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": "b", "commit": null}]),
            ..an_owner_task("261213-waiT", Some("nightwatch"), None, "quickdev")
        })
        .unwrap();
        let holds = |what: &str| {
            let w = waiting("261213-waiT").unwrap_or_else(|| panic!("the ticket {what}: the landing on bot/nightwatch waits for it"));
            assert_eq!((w.tickets.clone(), w.branch.as_str()), (vec!["261213-mErG".to_owned()], "bot/nightwatch"), "the ticket {what}");
            assert!(w.reason.ends_with("is open: a landing on the branch now would move the candidate it verifies, so this task lands once the ticket is approved or closed"), "the ticket {what}: {}", w.reason);
        };
        assert!(waiting("261213-waiT").is_none(), "no ticket for the branch: the landing goes on");

        let mut ticket = TaskRow {
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": "bot/nightwatch", "merge_source_commit": "ca5d1da7e"}]),
            ..an_owner_task("261213-mErG", Some("nightwatch"), None, crate::types::MERGE_WORKFLOW_NAME)
        };
        ticket.workflow_id = None;
        f.store.insert_task(&ticket).unwrap();
        holds("is opened and its run has not started");
        f.store.set_workflow_id("261213-mErG", "task-261213-mErG").unwrap();

        let started = |kind: &str, reason: Option<&str>| {
            let act = f.store.start_activity("261213-mErG", kind, Some(1)).unwrap();
            f.store.set_activity_reason(act, reason).unwrap();
            act
        };
        let ended = |act: i64, status: &str, result: Value| {
            f.store.finish_activity(act, 0.5, status, None, None).unwrap();
            if !result.is_null() {
                f.store.set_activity_result(act, &result).unwrap();
            }
        };
        let rebase = |outcome: &str, new_commit: Option<&str>, conflicts: &[&str]| {
            json!({"repo": "app", "branch": "bot/nightwatch", "target": "main", "outcome": outcome, "branch_moved": new_commit.is_some(), "old_commit": "ca5d1da7e", "new_commit": new_commit, "onto": "b", "conflicts": conflicts, "merge": true})
        };
        let gate = |verdict: &str| json!({"verdict": verdict, "item": "control-tests", "repo": "app"});
        let decided = |decision: &str| json!({"decision": decision, "actor": "host"});

        ended(started("rebase", None), "up-to-date", rebase("up-to-date", None, &[]));
        holds("is bringing the branch up to date");
        let run = started("verify:control-tests", None);
        holds("is verifying the candidate");
        ended(run, "red", gate("red"));
        ended(started("fix", None), "opened", json!({"kind": "fix", "task": "261213-fix1", "reds": ["control-tests: a_red"]}));
        holds("has a red candidate and waits for its fix task");
        let limit = started("approval", Some(crate::workflow::merge_fix_limit_reason(5, &["control-tests: a_red".to_owned()]).as_str()));
        holds("is stopped for a person at the fix limit");
        ended(limit, "continued", decided("continue"));
        ended(
            started("rebase", Some("the worktree is at k9, neither on main nor behind the tip of bot/nightwatch")),
            "unresolved",
            rebase("unresolved", None, &[]),
        );
        let stopped = started("approval", Some(crate::workflow::merge_stopped_reason(&["cannot bring bot/nightwatch up to date (repository app): the worktree is at k9".to_owned()]).as_str()));
        holds("is stopped for a person at a rebase it cannot finish");
        ended(stopped, "continued", decided("continue"));
        ended(
            started("rebase", Some("the rebase of bot/nightwatch onto main (onto b) is stopped: unmerged paths left: f")),
            "conflict",
            rebase("conflict", None, &["f"]),
        );
        let round = started("agent", None);
        holds("runs a resolution round");
        ended(round, "done", json!({"status": "done", "report": {"summary": "resolved f"}}));
        ended(started("rebase", None), "rebased", rebase("rebased", Some("ca5d1da8"), &[]));
        f.store.set_worktrees("261213-mErG", &[json!({"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": "bot/nightwatch", "merge_source_commit": "ca5d1da8"})]).unwrap();
        holds("has brought the branch up to date again and pinned the new tip as its candidate");
        ended(started("verify:control-tests", None), "green", gate("green"));
        let approval = started("approval", None);
        holds("is awaiting a person's approval");
        ended(approval, "approved", decided("approve"));
        holds("is approved and is checking its fast-forward");
        ended(started("merge", None), "green", json!({"outcome": "merged", "repos": [{"repo": "app", "commit": "ca5d1da8"}]}));
        holds("has fast-forwarded the project's branch and is not closed yet");

        assert!(f.store.close_task("261213-mErG", "completed", 1).unwrap(), "the approval lands the candidate and closes the ticket");
        ended(started("close", None), "completed", json!({"close_state": "completed"}));
        assert!(waiting("261213-waiT").is_none(), "the ticket decided: the landing goes on");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_merge_ticket_names_its_pinned_candidate_and_a_task_on_the_branch_sees_the_ticket_in_its_own_project_only() {
        let d = crate::test_dir("api-merge-candidate");
        let store = Store::open(&d.join("home")).unwrap();
        let ticket = TaskRow {
            id: "261213-mErG".to_owned(), project: "demo".to_owned(), created_by: "nightwatch".to_owned(), owner: Some("nightwatch".to_owned()), created_at: crate::store::now(),
            tags: json!(["merge"]), title: "merge bot/nightwatch".to_owned(), desc: "d".to_owned(), spec_files: json!([]), model_overrides: Value::Null,
            workflow: crate::types::MERGE_WORKFLOW_NAME.to_owned(), workflow_id: Some("wf".to_owned()),
            worktrees: json!([
                {"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": "bot/nightwatch", "merge_source_commit": "0123456789abcdef0123"},
                {"repo": "lib", "branch": "main", "base_commit": "b", "commit": null, "merge_source": "bot/nightwatch"}
            ]),
            rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        store.blocking().insert_task(&ticket).await.unwrap();
        let state = a_quiet_api_state(&d, store.reopen().unwrap()).await;
        let v = merge_view(&state, &state.store.blocking().task("261213-mErG").await.unwrap().unwrap()).await;
        assert_eq!(
            v["candidate"],
            json!([
                {"repo": "app", "source": "bot/nightwatch", "target": "main", "commit": "0123456789abcdef0123"},
                {"repo": "lib", "source": "bot/nightwatch", "target": "main", "commit": null}
            ]),
            "the candidate is the tip the ticket verified, per repository: {v}"
        );
        assert_eq!((v["branch"].as_str(), v["target"].as_str()), (Some("bot/nightwatch"), Some("main")), "the rest of the view stands");
        assert!(merge_candidate(&merge_ticket_row("261213-othR")).is_empty(), "a ticket whose row names no source names no candidate");
        assert_eq!(merge_tickets_for_branch(&state.store, "demo", "bot/nightwatch").len(), 1, "the open tickets for the branch");
        assert!(merge_tickets_for_branch(&state.store, "elsewhere", "bot/nightwatch").is_empty(), "in its own project only");
        assert!(merge_tickets_on(&state.store, "demo", "app", "bot/nightwatch").len() == 1 && merge_tickets_on(&state.store, "demo", "lib", "bot/nightwatch").len() == 1, "the ticket covers every repository its branch exists in");
        assert!(
            merge_tickets_on(&state.store, "demo", "gateway", "bot/nightwatch").is_empty() && merge_tickets_on(&state.store, "demo", "app", "main").is_empty(),
            "a landing is held by a ticket that covers its repository and its source branch, and by nothing else"
        );
        state.store.blocking().close_task("261213-mErG", "completed", 1).await.unwrap();
        assert!(merge_tickets_open(&state.store, "demo").is_empty(), "a decided ticket is open no longer");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn an_open_merge_tickets_task_view_carries_what_its_branch_holds_over_the_target_per_repository_before_any_candidate_exists() {
        let d = crate::test_dir("api-merge-row-load");
        let ws = d.join("ws");
        let mut bases = BTreeMap::new();
        for (repo, commits) in [("app", 2), ("lib", 1), ("docs", 0)] {
            let dir = ws.join(repo);
            std::fs::create_dir_all(&dir).unwrap();
            let g = |a: &[&str]| crate::project::git(&dir, a).unwrap();
            g(&["init", "-q", "-b", "main"]);
            std::fs::write(dir.join("f"), "one").unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "ticket 261213-basE: one"]);
            bases.insert(repo, g(&["rev-parse", "HEAD"]));
            g(&["checkout", "-q", "-b", "bot/nightwatch"]);
            for i in 0..commits {
                std::fs::write(dir.join("f"), format!("{repo} {i}")).unwrap();
                g(&["add", "-A"]);
                let subject = format!("ticket 261213-abc{i}: {repo} work");
                g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", &subject]);
            }
            g(&["checkout", "-q", "main"]);
        }
        std::fs::write(
            ws.join("app/sandbar.project"),
            "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[[repositories]]\nid = \"lib\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[[repositories]]\nid = \"docs\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n",
        )
        .unwrap();
        std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
        let ticket = TaskRow {
            id: "261213-mErG".to_owned(), project: "demo".to_owned(), created_by: "nightwatch".to_owned(), owner: Some("nightwatch".to_owned()), created_at: crate::store::now(),
            tags: json!(["merge"]), title: "merge bot/nightwatch".to_owned(), desc: "d".to_owned(), spec_files: json!([]), model_overrides: Value::Null,
            workflow: crate::types::MERGE_WORKFLOW_NAME.to_owned(), workflow_id: None,
            worktrees: json!(["app", "lib", "docs"].iter().map(|repo| json!({"repo": repo, "branch": "main", "base_commit": bases[repo], "commit": null, "merge_source": "bot/nightwatch"})).collect::<Vec<_>>()),
            rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        store.insert_task(&ticket).unwrap();
        store.insert_task(&an_owner_task("261213-tskT", Some("nightwatch"), None, "quickdev")).unwrap();
        let state = a_quiet_api_state(&d, store.reopen().unwrap()).await;
        let list = |state: Arc<ApiState>| list_tasks(State(state), Query(ListQuery { project: Some("demo".into()), state: None, tags: None, limit: Some(100) }));
        let rows = response_json(list(state.clone()).await).await;
        let row_of = |rows: &Value, id: &str| rows.as_array().unwrap().iter().find(|r| r["id"] == id).unwrap_or_else(|| panic!("{id} is listed: {rows}")).clone();
        let row = row_of(&rows, "261213-mErG");
        assert_eq!(row["state"], json!("pending"), "no run has started, so no candidate exists: the figures are the branches' as they stand now");
        let distance = json!([
            {"repo": "app", "target": "main", "source": "bot/nightwatch", "ahead": 2, "behind": 0},
            {"repo": "lib", "target": "main", "source": "bot/nightwatch", "ahead": 1, "behind": 0},
            {"repo": "docs", "target": "main", "source": "bot/nightwatch", "ahead": 0, "behind": 0}
        ]);
        assert_eq!(row["distance"], distance, "the commits the source holds over the target, per repository: {}", row["distance"]);
        let commits = row["commits"].as_array().unwrap();
        assert_eq!(commits.len(), 3, "app's two and lib's one; the level repository brings none: {}", row["commits"]);
        let said: Vec<&str> = commits.iter().map(|c| c.as_str().unwrap()).collect();
        assert!(said.iter().filter(|c| c.starts_with("app: ")).count() == 2 && said.iter().filter(|c| c.starts_with("lib: ")).count() == 1, "each line names its repository: {said:?}");
        assert!(said.iter().all(|c| c.contains("ticket 261213-abc")), "and the commit it would bring: {said:?}");
        let detail = response_json(get_task(State(state.clone()), AxumPath("261213-mErG".to_owned())).await).await;
        assert_eq!((detail["distance"].clone(), detail["commits"].clone()), (row["distance"].clone(), row["commits"].clone()), "the ticket's own view says the same");
        let view = merge_view(&state, &ticket).await;
        assert_eq!((view["distance"].clone(), view["commits"].clone()), (row["distance"].clone(), row["commits"].clone()), "and so does the merge view: one reading of the branches for all three");
        let task = row_of(&rows, "261213-tskT");
        assert!(task.get("distance").is_none() && task.get("commits").is_none(), "an ordinary task carries neither: {task}");

        state.store.blocking().close_task("261213-mErG", "canceled", 1).await.unwrap();
        let rows = response_json(list(state.clone()).await).await;
        let closed = row_of(&rows, "261213-mErG");
        assert_eq!(closed["state"], json!("closed"), "{closed}");
        assert!(closed.get("distance").is_none() && closed.get("commits").is_none(), "a closed ticket brings nothing in any more, so its row carries no load: {closed}");
        let closed = state.store.blocking().task("261213-mErG").await.unwrap().unwrap();
        assert_eq!(merge_view(&state, &closed).await["distance"], distance, "its merge view still reads the branches");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_red_candidate_opens_a_fix_task_the_bot_owns_on_its_branch_titled_from_the_reds_and_briefed_like_a_rework() {
        let f = round_fixture("api-merge-fix");
        a_bot_session(&f.store, "demo", "nightwatch", "261207-b0t1");
        let base = crate::project::git(&f.repo, &["rev-parse", "HEAD"]).unwrap();
        let bot = a_branch(&f, "bot/nightwatch", &[("bot.txt", "the bot's work\n")], "ticket 261206-abcD: the bot's work");
        assert_ne!(bot, base);
        std::fs::write(
            f.repo.join("sandbar.project"),
            "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[roles.developer]\nagent = \"pi\"\nmodel = \"m\"\npermission = \"workspace-write\"\n",
        )
        .unwrap();
        let mut ticket = merge_ticket_row("261207-mErG");
        ticket.owner = Some("nightwatch".into());
        ticket.worktrees = json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null, "merge_source": "bot/nightwatch"}]);
        f.store.insert_task(&ticket).unwrap();
        let input = crate::types::MergeFixIn {
            ticket: "261207-mErG".into(),
            fix_no: 1,
            project: "demo".into(),
            owner: "nightwatch".into(),
            branch: "bot/nightwatch".into(),
            reds: vec!["no-comments: 93 finding(s)".to_owned(), "control-tests: cli::tests::a_red".to_owned()],
            red_briefs: vec![
                "no-comments (repository app): verdict red — 93 finding(s)\nFindings:\n- control/src/api.rs:12 comment.rs (// the old rule)".to_owned(),
                "control-tests (repository app): verdict red — cli::tests::a_red".to_owned(),
            ],
        };
        let out = crate::activities::Acts::merge_fix_step(&f.ctx, input.clone()).unwrap();
        let t = f.store.task(&out.task).unwrap().unwrap();
        assert_eq!((t.owner.as_deref(), t.created_by.as_str()), (Some("nightwatch"), "nightwatch"), "created by the bot and owned by it from the moment it is opened");
        assert_eq!(t.title, "fix bot/nightwatch for merge 261207-mErG: no-comments, control-tests");
        assert_eq!(t.tags, json!(["merge-fix", "261207-mErG"]), "found by its ticket");
        assert_eq!((t.workflow.as_str(), t.workflow_id.as_deref(), out.workflow_id.as_str()), ("quickdev", Some(out.workflow_id.as_str()), out.workflow_id.as_str()), "the project's own task workflow, under the id every task's run has: {}", out.workflow_id);
        for words in [
            "The merge ticket 261207-mErG for bot/nightwatch ran the project's verifications on the candidate and found the rows below red.",
            "Fix every one of them on this branch: the task lands on bot/nightwatch, the ticket then brings the branch up to date and runs its verifications again, and a person approves the merge.",
            "Never approve the merge ticket yourself: a merge is a person's decision.",
            "1. no-comments (repository app): verdict red — 93 finding(s)\nFindings:\n- control/src/api.rs:12 comment.rs (// the old rule)",
            "2. control-tests (repository app): verdict red — cli::tests::a_red",
        ] {
            assert!(t.desc.contains(words), "{words}:\n{}", t.desc);
        }
        let w = &t.worktrees[0];
        assert_eq!((w["branch"].as_str(), w["base_commit"].as_str()), (Some("bot/nightwatch"), Some(bot.as_str())), "it lands on the bot's branch and its worktree starts from the branch's tip: {w}");
        assert!(w.get("merge_source").is_none(), "an ordinary task's worktree entry, nothing of a ticket's: {w}");
        assert!(std::path::Path::new(out.input.repos[0].worktree.as_str()).join(".git").exists(), "a worktree of its own: {}", out.input.repos[0].worktree);
        assert_eq!((out.input.task.as_str(), out.input.repos[0].branch.as_str(), out.input.role.as_str(), out.input.model.as_str()), (out.task.as_str(), "bot/nightwatch", "developer", "m"), "what its run starts from");
        let rows = f.store.activities_of("261207-mErG").unwrap();
        assert_eq!((rows.len(), rows[0].kind.as_str(), rows[0].status.as_deref()), (1, "fix", Some("opened")));
        let result = rows[0].result.as_ref().unwrap();
        assert_eq!((result["task"].as_str(), result["reds"].clone(), result["owner"].as_str()), (Some(out.task.as_str()), json!(["no-comments: 93 finding(s)", "control-tests: cli::tests::a_red"]), Some("nightwatch")));

        let again = crate::activities::Acts::merge_fix_step(&f.ctx, input.clone()).unwrap();
        assert_eq!(again.task, out.task, "the same fix number is one task: a retried activity opens no second one");
        assert_eq!(f.store.activities_of("261207-mErG").unwrap().len(), 1, "and no second row");
        let two = crate::activities::Acts::merge_fix_step(&f.ctx, crate::types::MergeFixIn { fix_no: 2, ..input.clone() }).unwrap();
        assert_ne!(two.task, out.task, "the next fix number is the next task");

        let refused = crate::activities::Acts::merge_fix_step(&f.ctx, crate::types::MergeFixIn { fix_no: 3, project: "elsewhere".into(), ..input.clone() }).unwrap_err();
        assert!(refused.to_string().contains("project \"elsewhere\" is not registered"), "{refused:#}");
        let rows = f.store.activities_of("261207-mErG").unwrap();
        let last = rows.last().unwrap();
        assert_eq!((last.kind.as_str(), last.status.as_deref(), last.round), ("fix", Some("error"), Some(3)), "a failure is a row that says why: {last:?}");
        assert!(last.reason.as_deref().unwrap_or("").contains("project \"elsewhere\" is not registered"), "{:?}", last.reason);
        let said: Vec<Value> = f.ctx.events.after(0).iter().map(|e| e.change.clone()).collect();
        assert!(said.iter().any(|c| c["kind"] == "fix" && c["status"] == "error" && c["reason"].as_str().unwrap_or("").contains("is not registered")), "{said:?}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn a_bot_cannot_approve_a_merge_ticket_whatever_it_waits_for_and_a_person_decides_everything() {
        let d = crate::test_dir("api-merge-approve");
        let store = Store::open(&d).unwrap();
        let ticket = merge_ticket_row("261207-mErG");
        store.insert_task(&TaskRow { owner: Some("nightwatch".into()), created_by: "nightwatch".into(), ..ticket }).unwrap();
        for kind in [WaitKind::Approval, WaitKind::Rework, WaitKind::Rebase, WaitKind::Round] {
            let refusal = authority_refusal("nightwatch", Some("nightwatch"), true, "261207-mErG", "approve").expect("a bot never approves a merge ticket");
            assert_eq!((refusal.status, refusal.code), (StatusCode::FORBIDDEN, "merge-ticket-needs-a-person"), "{kind:?}: {}", refusal.message);
            assert!(refusal.message.contains("a merge ticket is approved by a person, not a bot; bot nightwatch may not approve task 261207-mErG"), "{kind:?}: {}", refusal.message);
            let r = bot_sign_refusal(&store, "261207-mErG", "nightwatch").unwrap_err();
            assert_eq!(r.code, "merge-ticket-needs-a-person", "{kind:?}: the store path refuses before it reads a row");
            let approve = decision_refusal("261207-mErG", "approve", Some(kind));
            assert_eq!(approve.is_none(), kind == WaitKind::Approval, "{kind:?}: only the landing approval takes an approve, and only a person's: {:?}", approve.map(|f| f.code));
            let cont = decision_refusal("261207-mErG", "continue", Some(kind)).map(|f| f.code);
            assert_eq!(cont.as_deref(), if kind == WaitKind::Approval { Some("task-not-stopped") } else { None }, "{kind:?}: continue is the way on wherever nothing can land");
            assert!(authority_refusal("host", Some("nightwatch"), true, "261207-mErG", "approve").is_none() && authority_refusal("host", Some("nightwatch"), true, "261207-mErG", "continue").is_none(), "{kind:?}: a person approves and continues any ticket");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_merge_run_opens_the_waits_a_continue_goes_through_and_the_approval_beside_them() {
        let source = include_str!("../../workflow/merge.rs");
        let start = source.find("pub struct Merge {").expect("the merge workflow's state");
        let end = source[start..].find("struct MergeLatch").map(|i| start + i).expect("the merge workflow's latch, after its steps");
        let mut kinds: Vec<String> = Vec::new();
        let mut rest = &source[start..end];
        while let Some(at) = rest.find("WaitKind::") {
            let after = &rest[at + "WaitKind::".len()..];
            let name: String = after.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if name != "as_str" && !kinds.contains(&name) {
                kinds.push(name);
            }
            rest = after;
        }
        let mut sorted = kinds.clone();
        sorted.sort();
        assert_eq!(sorted, vec!["Approval", "Rebase", "Rework", "Round"], "the merge run's waits: {kinds:?}");
        for kind in [WaitKind::Rework, WaitKind::Rebase, WaitKind::Round] {
            assert!(kind.continues() && kind.accepts("continue") && decision_refusal("261207-mErG", "continue", Some(kind)).is_none(), "{kind:?}: the API's continue goes through at a wait the merge run opens");
        }
        assert!(!WaitKind::Approval.accepts("continue") && WaitKind::Approval.accepts("approve"), "the approval wait is a person's: an approve or a reject ends it, a continue does not");
    }

    const MERGE_RULE: &str = "Merge ticket for bot/nightwatch: the ticket brings the branch up to date and pins that tip as its candidate, the project's verifications run on that commit (a red candidate is the bot's to fix), a person approves it and the project branch fast-forwards to it, never to a later tip; when the project's branch has moved by then, the ticket brings the candidate up to date again and verifies it before it lands, and refuses only where that rebase stops on a conflict; while the ticket is open, other landings on the branch wait for it. The bot never approves it.";

    fn a_carried_branch(ws: &Path, repo: &str, commits: &[(&str, &str)]) -> String {
        let dir = ws.join(repo);
        let g = |args: &[&str]| crate::project::git(&dir, args).unwrap();
        g(&["checkout", "-q", "-b", "bot/nightwatch"]);
        for (subject, text) in commits {
            std::fs::write(dir.join("carried"), text).unwrap();
            g(&["add", "-A"]);
            g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", subject]);
        }
        let tip = g(&["rev-parse", "HEAD"]);
        g(&["checkout", "-q", "main"]);
        tip
    }

    async fn the_opened_merge_description(ws: &Path, store: Store) -> String {
        a_bot_session(&store, "demo", "nightwatch", "s-nightwatch");
        let s = a_quiet_api_state(ws.parent().unwrap(), store).await;
        assert!(open_merge(&s, "demo", "nightwatch", None, "nightwatch", None).await.is_err(), "the quiet state has no temporal; the ticket is stored before that fails");
        s.store.blocking().tasks(Some("demo"), None, 1000).await.unwrap().into_iter().find(|t| t.workflow == crate::types::MERGE_WORKFLOW_NAME).expect("the merge ticket").desc
    }

    #[tokio::test]
    async fn a_merge_tickets_description_lists_the_tasks_the_candidate_carries_each_once_in_commit_order() {
        let (ws, store) = twelve_repository_workspace("api-merge-description-tasks");
        let one = a_carried_branch(&ws, "a", &[("ticket 261213-onE1: the first task's commit", "1"), ("wip", "2"), ("ticket 261213-twO2: the second task's commit", "3"), ("ticket 261213-onE1: the first task again", "4")]);
        let two = a_carried_branch(&ws, "b", &[("ticket 261214-thr3: the third task's commit", "5")]);
        for (id, title) in [("261213-onE1", "The first task"), ("261213-twO2", "The second task"), ("261214-thr3", "The third task")] {
            store.insert_task(&TaskRow { title: title.into(), ..task_row(id) }).unwrap();
        }
        let desc = the_opened_merge_description(&ws, store).await;
        let per_repository = format!("\nCandidate commit per repository:\n- a: {one} bot/nightwatch -> main\n- b: {two} bot/nightwatch -> main\n\n");
        assert!(desc.starts_with("Tasks the candidate carries:\n- 261213-onE1: The first task\n- 261213-twO2: The second task\n- 261214-thr3: The third task\n"), "{desc}");
        assert_eq!(desc.matches("- 261213-onE1:").count(), 1, "a task is listed once, where its first commit stands");
        assert!(!desc.contains("wip") && !desc.contains("first task again"), "a commit that names no ticket, and a second commit of a listed task, add no line: {desc}");
        assert!(desc.contains(&per_repository), "the candidate commit per repository, after the list: {desc}");
        assert!(desc.ends_with(MERGE_RULE), "the rule paragraph stays as it was, after both: {desc}");
        assert_eq!(desc.find("- 261213-onE1:").unwrap() < desc.find(&per_repository).unwrap(), true, "{desc}");
    }

    #[tokio::test]
    async fn a_merge_tickets_description_lists_a_task_with_no_row_by_its_commit_subject() {
        let (ws, store) = twelve_repository_workspace("api-merge-description-no-row");
        let tip = a_carried_branch(&ws, "a", &[("ticket 261213-onE1: the first task's commit", "1"), ("ticket 261213-twO2: the gone task's commit", "2"), ("ticket 261213-twO2: the gone task's second commit", "3")]);
        store.insert_task(&TaskRow { title: "The first task".into(), ..task_row("261213-onE1") }).unwrap();
        let desc = the_opened_merge_description(&ws, store).await;
        assert!(desc.starts_with("Tasks the candidate carries:\n- 261213-onE1: The first task\n- 261213-twO2: the gone task's commit\n"), "a task whose row is gone is listed by id with its first commit's subject: {desc}");
        assert!(desc.contains(&format!("- a: {tip} bot/nightwatch -> main")), "{desc}");
    }

    #[tokio::test]
    async fn a_merge_ticket_for_one_task_lists_it_as_one_bullet_and_one_for_no_task_says_so() {
        let (ws, store) = twelve_repository_workspace("api-merge-description-one");
        let tip = a_carried_branch(&ws, "a", &[("ticket 261213-PhQj: its commit", "1")]);
        store.insert_task(&TaskRow { title: "The control plane wakes a bot for its own waiting task; no subscription that can lapse".into(), ..task_row("261213-PhQj") }).unwrap();
        let desc = the_opened_merge_description(&ws, store).await;
        assert!(
            desc.starts_with(&format!("Tasks the candidate carries:\n- 261213-PhQj: The control plane wakes a bot for its own waiting task; no subscription that can lapse\n\nCandidate commit per repository:\n- a: {tip} bot/nightwatch -> main\n\n")),
            "one task is listed like several: {desc}"
        );
        assert!(desc.ends_with(MERGE_RULE), "{desc}");

        let (ws, store) = twelve_repository_workspace("api-merge-description-none");
        a_carried_branch(&ws, "a", &[("a commit that names no ticket", "1")]);
        let desc = the_opened_merge_description(&ws, store).await;
        assert!(desc.starts_with("Tasks the candidate carries: none — no commit between the project's branch and the candidate names a ticket.\n"), "{desc}");
    }
