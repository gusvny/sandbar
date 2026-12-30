    use super::*;

    #[tokio::test]
    async fn a_person_hands_a_running_task_to_a_bot_and_takes_it_back_and_the_landing_target_never_moves() {
        let f = round_fixture("api-owner-handover");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let loaded = crate::project::load_workspace(&ws).unwrap();
        a_bot_session(&f.store, "demo", "nightwatch", "251130-b0t1");
        a_bot_session(&f.store, "demo", "watcher", "251130-b0t2");
        let round = f.store.blocking().start_activity(&f.task, "agent", Some(1)).await.unwrap();
        assert!(f.store.blocking().activities_of(&f.task).await.unwrap().iter().find(|a| a.id == round).unwrap().status.is_none());

        let ch = owner_change_plan(&f.store, &loaded, &f.task, "host", Some("nightwatch".into())).unwrap().expect("a person hands the task to a bot of its project");
        assert_eq!((ch.from.as_deref(), ch.to.as_deref()), (None, Some("nightwatch")));
        assert_eq!(ch.line, "nightwatch took this task");
        let act = apply_owner_change(&f.store, &ch).unwrap();
        let errors = announce_owner_change(&f.store, &f.ctx.data_dir, &ch).await;
        assert!(errors.is_empty(), "the bot's session line is written: {errors:?}");

        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        assert_eq!(t.owner.as_deref(), Some("nightwatch"));
        assert_eq!(t.worktrees[0]["branch"], "main", "the task was opened by a person: where it lands was fixed then, and the hand-over moves only who decides");
        assert_eq!(crate::activities::landing_target(&f.store, &f.task, "app", "main"), "main");
        assert!(!crate::activities::lands_on_a_bot_branch(&t), "the task still lands on the project's branch");
        assert_eq!(crate::activities::signing_owner(&t), Some("nightwatch"), "and the bot it was handed to signs its landing there (261210-jGr6)");
        assert_eq!(t.workflow_id.as_deref(), Some("wf"), "the run is untouched");
        assert_eq!(t.close_state, None);
        let acts = f.store.blocking().activities_of(&f.task).await.unwrap();
        let owner_row = acts.iter().find(|a| a.kind == "owner").expect("one owner activity row");
        assert_eq!((owner_row.id, owner_row.status.as_deref()), (act, Some("changed")));
        assert_eq!(owner_row.reason.as_deref(), Some("nightwatch took this task"), "the step shows the sentence");
        let recorded = owner_row.result.clone().unwrap_or(Value::Null);
        assert_eq!(recorded["actor"], "host");
        assert!(recorded["from"].is_null() && recorded["to"] == "nightwatch", "from → to on the row: {recorded}");
        assert_eq!(recorded["line"], "nightwatch took this task");
        assert!(acts.iter().find(|a| a.id == round).unwrap().status.is_none(), "a hand-over stops no round");

        assert!(authorized_task(&f.store, &f.task, "nightwatch", "approve").is_ok());
        assert_eq!(authorized_task(&f.store, &f.task, "watcher", "approve").unwrap_err().status, StatusCode::FORBIDDEN);
        assert!(authorized_task(&f.store, &f.task, "host", "approve").is_ok());

        let bot = f.store.blocking().bot_by_name("demo", "nightwatch").await.unwrap().unwrap();
        let messages = crate::sessions::session_messages_read(&f.store, &bot).await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, "system");
        assert_eq!(messages[0].text, format!("task {}: handed to you by host", f.task));

        let ch = owner_change_plan(&f.store, &loaded, &f.task, "host", None).unwrap().expect("a person takes the task back");
        assert_eq!(ch.line, "you took this back from nightwatch");
        apply_owner_change(&f.store, &ch).unwrap();
        assert!(announce_owner_change(&f.store, &f.ctx.data_dir, &ch).await.is_empty());
        let t = f.store.blocking().task(&f.task).await.unwrap().unwrap();
        assert_eq!(t.owner, None, "the task is a person's again");
        assert_eq!(t.worktrees[0]["branch"], "main");
        assert_eq!(crate::activities::landing_target(&f.store, &f.task, "app", "bot/nightwatch"), "main", "the landing reads the row's branch, never the owner");
        let owner_rows: Vec<_> = f.store.blocking().activities_of(&f.task).await.unwrap().into_iter().filter(|a| a.kind == "owner").collect();
        assert_eq!(owner_rows.len(), 2, "one row per change, oldest first");
        assert_eq!(owner_rows[1].result.as_ref().unwrap()["from"], "nightwatch");
        assert!(owner_rows[1].result.as_ref().unwrap()["to"].is_null());
        let bot = f.store.blocking().bot_by_name("demo", "nightwatch").await.unwrap().unwrap();
        let messages = crate::sessions::session_messages_read(&f.store, &bot).await.unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].text, format!("task {}: taken back by host; it is not yours any more", f.task));
        assert!(owner_change_plan(&f.store, &loaded, &f.task, "host", None).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn two_tickets_handed_to_one_bot_take_one_slot_and_the_second_waits_in_the_queue() {
        let f = round_fixture("api-owner-slot");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let loaded = crate::project::load_workspace(&ws).unwrap();
        a_bot_session(&f.store, "demo", "nightwatch", "251130-b0t1");
        f.store.insert_task(&an_owner_task("261209-tw02", None, None, "quickdev")).unwrap();
        let first_round = f.store.blocking().start_activity(&f.task, "agent", Some(1)).await.unwrap();
        let second_round = f.store.blocking().start_activity("261209-tw02", "agent", Some(1)).await.unwrap();
        assert!(first_round != second_round);

        let first = owner_change_plan(&f.store, &loaded, &f.task, "host", Some("nightwatch".into())).unwrap().expect("a person hands the first ticket over");
        apply_owner_change(&f.store, &first).unwrap();
        let started = hand_over_takes_the_slot(&f.store, &ws, &first, 1).unwrap().expect("its running round is the bot's now, so it takes the bot's slot");
        assert!(started.started, "the first round runs: {started:?}");
        assert!(started.running == 0, "it was the bot's only round: {started:?}");

        let second = owner_change_plan(&f.store, &loaded, "261209-tw02", "host", Some("nightwatch".into())).unwrap().expect("a person hands the second ticket over too");
        apply_owner_change(&f.store, &second).unwrap();
        let queued = hand_over_takes_the_slot(&f.store, &ws, &second, 1).unwrap().expect("its round asks for the same slot");
        assert!(!queued.started, "one slot, so the second waits: {queued:?}");
        assert!(queued.reason.contains("1 running, at most 1") && queued.reason.contains("1st in line"), "the same reason the workflow path prints: {}", queued.reason);
        assert!(queued.reason.starts_with("queued since "), "{}", queued.reason);
        assert_eq!((queued.running, queued.max, queued.place), (1, 1, 1));

        assert!(ws.join(".sandbar/runs").join("261209-tw02").join("run").join("stop").exists(), "the round that was running is asked to yield, so the count and the board agree");
        assert!(!ws.join(".sandbar/runs").join(&f.task).join("run").join("stop").exists(), "the round that took the slot keeps running");
        let rows = f.store.blocking().activities_of("261209-tw02").await.unwrap();
        let row = rows.iter().find(|a| a.kind == "slot").expect("the queued ticket carries its slot row");
        assert_eq!((row.status.as_deref(), row.reason.as_deref()), (None, Some(queued.reason.as_str())), "{row:?}");
        assert_eq!(f.store.blocking().open_slot_reason("261209-tw02").await.unwrap().as_deref(), Some(queued.reason.as_str()), "the workflow reads the same reason off the row");
        assert!(f.store.blocking().open_slot_reason(&f.task).await.unwrap().is_none(), "the round that holds the slot is not in the queue");
        assert_eq!(f.store.blocking().last_activity_of_kind(&f.task, "slot").await.unwrap().unwrap().status.as_deref(), Some("started"), "the hand-over's own round took its slot");
        let _ = (first_round, second_round);
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_ticket_whose_review_is_running_is_queued_when_it_is_handed_over_the_limit() {
        let f = round_fixture("api-owner-slot-review");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let loaded = crate::project::load_workspace(&ws).unwrap();
        a_bot_session(&f.store, "demo", "nightwatch", "251130-b0t1");
        f.store.insert_task(&an_owner_task("261209-rvw2", None, None, "quickdev")).unwrap();
        let busy = f.store.blocking().start_activity(&f.task, "agent", Some(1)).await.unwrap();
        let first = owner_change_plan(&f.store, &loaded, &f.task, "host", Some("nightwatch".into())).unwrap().expect("a person hands its own running ticket over");
        apply_owner_change(&f.store, &first).unwrap();
        assert!(hand_over_takes_the_slot(&f.store, &ws, &first, 1).unwrap().expect("its round takes the bot's slot").started);
        let review = f.store.blocking().start_activity("261209-rvw2", "review", Some(1)).await.unwrap();
        assert_ne!(busy, review);
        assert_eq!(f.store.blocking().running_tasks_of("demo", "nightwatch").await.unwrap(), 1, "the bot holds the one round it is allowed");

        let ch = owner_change_plan(&f.store, &loaded, "261209-rvw2", "host", Some("nightwatch".into())).unwrap().expect("a person hands the ticket over");
        apply_owner_change(&f.store, &ch).unwrap();
        let queued = hand_over_takes_the_slot(&f.store, &ws, &ch, 1).unwrap().expect("its review round is a round of the bot's, so it asks for a slot");
        assert!(!queued.started, "the bot is at its limit: {queued:?}");
        assert!(queued.reason.contains("1 running, at most 1") && queued.reason.contains("1st in line"), "{}", queued.reason);
        assert!(ws.join(".sandbar/runs").join("261209-rvw2").join("run").join("stop").exists(), "the review round is asked to yield");
        assert_eq!(f.store.blocking().open_slot_reason("261209-rvw2").await.unwrap().as_deref(), Some(queued.reason.as_str()));
        assert_eq!(f.store.blocking().running_tasks_of("demo", "nightwatch").await.unwrap(), 1, "one busy task, not two: the queued ticket is not running");

        f.store.insert_task(&an_owner_task("261209-th03", None, None, "quickdev")).unwrap();
        let behind = f.store.blocking().round_slot("261209-th03", "demo", "nightwatch", 1, 1).await.unwrap();
        assert!(!behind.started, "{behind:?}");
        assert!(behind.reason.contains("1 running, at most 1"), "the next ticket waits behind one round, never two: {}", behind.reason);
        let _ = (busy, review);
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_ticket_taken_back_from_a_queue_leaves_its_place_and_waits_for_its_person() {
        let f = round_fixture("api-owner-queue-takeback");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let loaded = crate::project::load_workspace(&ws).unwrap();
        a_bot_session(&f.store, "demo", "nightwatch", "251130-b0t1");
        f.store.insert_task(&an_owner_task("261209-tkb2", None, None, "quickdev")).unwrap();
        f.store.blocking().start_activity(&f.task, "agent", Some(1)).await.unwrap();
        f.store.blocking().start_activity("261209-tkb2", "agent", Some(1)).await.unwrap();

        let hand = owner_change_plan(&f.store, &loaded, &f.task, "host", Some("nightwatch".into())).unwrap().expect("a person hands the running ticket over");
        apply_owner_change(&f.store, &hand).unwrap();
        assert!(hand_over_takes_the_slot(&f.store, &ws, &hand, 1).unwrap().expect("its round takes the bot's slot").started);
        let second = owner_change_plan(&f.store, &loaded, "261209-tkb2", "host", Some("nightwatch".into())).unwrap().expect("and the second ticket over too");
        apply_owner_change(&f.store, &second).unwrap();
        let queued = hand_over_takes_the_slot(&f.store, &ws, &second, 1).unwrap().expect("it queues behind the first");
        assert!(!queued.started, "{queued:?}");
        assert!(f.store.blocking().open_slot_reason("261209-tkb2").await.unwrap().is_some());

        let back = owner_change_plan(&f.store, &loaded, "261209-tkb2", "host", None).unwrap().expect("the person takes it back");
        apply_owner_change(&f.store, &back).unwrap();
        assert!(hand_over_takes_the_slot(&f.store, &ws, &back, 1).unwrap().is_none(), "a person's task asks for no bot's slot");
        assert!(f.store.blocking().open_slot_reason("261209-tkb2").await.unwrap().is_none(), "its place in the bot's queue is gone, so nothing says it waits for a slot");
        let rows: Vec<_> = f.store.blocking().activities_of("261209-tkb2").await.unwrap().into_iter().filter(|a| a.kind == "slot").collect();
        assert_eq!(rows.iter().map(|r| r.status.clone()).collect::<Vec<_>>(), vec![Some("released".to_owned())], "the place it held is given up, never left open: {rows:?}");
        let person = f.store.blocking().start_round_slot("261209-tkb2", 1).await.unwrap();
        assert!(person.started, "a person's round runs at once: {person:?}");
        assert!(f.store.blocking().open_slot_reason("261209-tkb2").await.unwrap().is_none(), "and leaves nothing that reads as queued");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_hands_its_own_task_back_and_the_landing_target_stays_on_its_branch() {
        let f = round_fixture("api-owner-bot-hand-back");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let loaded = crate::project::load_workspace(&ws).unwrap();
        a_bot_session(&f.store, "demo", "nightwatch", "251130-b0t1");
        a_bot_session(&f.store, "demo", "watcher", "251130-b0t2");
        let bot_task = "261206-bacK";
        f.store.insert_task(&TaskRow {
            id: bot_task.into(), project: "demo".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()), created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}), workflow: "quickdev".into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": "b", "commit": null}]),
            rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        for to in [Some("watcher".to_owned()), None] {
            let ch = owner_change_plan(&f.store, &loaded, bot_task, "host", to.clone()).unwrap().expect("the owner changes");
            apply_owner_change(&f.store, &ch).unwrap();
            assert!(announce_owner_change(&f.store, &f.ctx.data_dir, &ch).await.is_empty());
            let t = f.store.blocking().task(bot_task).await.unwrap().unwrap();
            assert_eq!(t.worktrees[0]["branch"], "bot/nightwatch", "the landing target stays the creating bot's branch: {:?}", t.worktrees);
            assert_eq!(crate::activities::landing_target(&f.store, bot_task, "app", "main"), "bot/nightwatch");
            let acts = f.store.blocking().activities_of(bot_task).await.unwrap();
            let view = row_view(&t, "running", None, None, &acts, None, None, None, false).view;
            assert_eq!(crate::cli::task::lands_on_line(&view), format!("  owner {}  lands on bot/nightwatch", to.as_deref().unwrap_or("-")), "who may decide moved; where it lands did not");
        }
        assert_eq!(f.store.blocking().activities_of(bot_task).await.unwrap().iter().filter(|a| a.kind == "owner").count(), 2, "one owner row per change");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn a_merge_ticket_shows_the_red_a_landing_on_its_branch_carried() {
        let f = round_fixture("api-merge-landing-reds");
        let g = |a: &[&str]| crate::project::git(&f.repo, a).unwrap();
        let base = g(&["rev-parse", "HEAD"]);
        std::fs::write(f.wt.join("red-landing.txt"), "landed red\n").unwrap();
        crate::project::git(&f.wt, &["add", "-A"]).unwrap();
        crate::project::git(&f.wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "ticket 261206-redL: landed red"]).unwrap();
        let red_commit = crate::project::git(&f.wt, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(f.wt.join("green-landing.txt"), "landed green\n").unwrap();
        crate::project::git(&f.wt, &["add", "-A"]).unwrap();
        crate::project::git(&f.wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "ticket 261206-grnL: landed green"]).unwrap();
        let green_commit = crate::project::git(&f.wt, &["rev-parse", "HEAD"]).unwrap();
        g(&["update-ref", "refs/heads/bot/nightwatch", &green_commit]);
        let landed = |id: &str, commit: &str, status: &str| {
            f.store
                .insert_task(&TaskRow {
                    id: id.into(), project: "demo".into(), created_by: "nightwatch".into(), owner: None, created_at: crate::store::now(),
                    tags: json!([]), title: format!("title {id}"), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}), workflow: "quickdev".into(), workflow_id: Some("wf".into()),
                    worktrees: json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": base, "commit": commit}]),
                    rounds: 1, close_state: Some("completed".into()), modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
                })
                .unwrap();
            let act = f.store.start_activity(id, "land", Some(1)).unwrap();
            f.store.finish_land_activity(act, 0.1, status, Some("landed with the red re-verification on its receipt: control-tests: test_a")).unwrap();
            f.store
                .set_activity_result(act, &json!({"kind": "land", "status": status, "repo": "app", "commit": commit, "branch": "bot/nightwatch", "reds": ["control-tests: test_a"]}))
                .unwrap();
        };
        landed("261206-redL", &red_commit, "red");
        landed("261206-grnL", &green_commit, "green");
        let ticket = TaskRow {
            id: "261206-mErG".into(), project: "demo".into(), created_by: "host".into(), owner: Some("nightwatch".into()), created_at: crate::store::now(),
            tags: json!(["merge"]), title: "merge bot/nightwatch".into(), desc: "d".into(), spec_files: json!([]), model_overrides: Value::Null,
            workflow: crate::types::MERGE_WORKFLOW_NAME.into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null, "merge_source": "bot/nightwatch", "merge_source_commit": green_commit}]),
            rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        let reds = landing_reds(&f.store, &ticket);
        assert_eq!(reds.len(), 1, "the commit the ticket brings that landed red, and only that one: {reds:?}");
        assert_eq!((reds[0]["task"].as_str(), reds[0]["repo"].as_str(), reds[0]["commit"].as_str()), (Some("261206-redL"), Some("app"), Some(red_commit.as_str())));
        assert_eq!((reds[0]["branch"].as_str(), reds[0]["reds"].clone()), (Some("bot/nightwatch"), json!(["control-tests: test_a"])), "{reds:?}");
        assert!(reds[0]["reason"].as_str().unwrap_or("").starts_with("landed with the red re-verification on its receipt"), "{reds:?}");
        g(&["update-ref", "refs/heads/bot/watcher", &base]);
        let quiet = TaskRow { worktrees: json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null, "merge_source": "bot/watcher", "merge_source_commit": base}]), ..ticket.clone() };
        assert!(landing_reds(&f.store, &quiet).is_empty(), "a range that brings no red landing shows none");
        assert!(landing_reds(&f.store, &f.store.task(&f.task).unwrap().unwrap()).is_empty(), "an ordinary task's row brings nothing");
        let _ = std::fs::remove_dir_all(&f.d);
    }
