    use super::*;

    #[tokio::test]
    async fn continue_starts_the_next_round_of_the_bots_own_stopped_task_with_no_person_in_the_loop() {
        let f = bot_fixture("session-tools-bot-continue");
        let continuing = ContinuingDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.continuing = continuing.clone();
        let v = ctx.run(&BotActionArgs::Continue { task: "261205-stpT".into() }).await.unwrap();
        assert_eq!((v["action"].as_str(), v["task"].as_str(), v["continued_by"].as_str(), v["by"].as_str()), (Some("continue"), Some("261205-stpT"), Some("nightwatch"), Some("nightwatch")), "{v}");
        assert_eq!(v["view"]["approval"]["decision"], "continue", "the gate's answer, handed on as it is");
        assert_eq!(v["view"]["approval"]["actor"], "nightwatch", "the run records the bot, nobody relayed");
        assert!(v["line_error"].is_null(), "{v}");
        let line = v["recorded"].as_str().unwrap();
        assert!(line.starts_with("nightwatch continued 261205-stpT: the next round runs from the work the stopped one left, ") && ends_with_clock(line), "{line}");
        assert_eq!(continuing.continued(), vec![("261205-stpT".to_owned(), "nightwatch".to_owned())], "the person's call, handed the bot as its actor");

        let v = ctx.run(&BotActionArgs::Continue { task: "261205-rbsT".into() }).await.unwrap();
        assert_eq!((v["task"].as_str(), v["continued_by"].as_str()), (Some("261205-rbsT"), Some("nightwatch")), "{v}");
        assert_eq!(continuing.continued().len(), 2);

        let v = ctx.run(&BotActionArgs::Continue { task: "261205-redT".into() }).await.unwrap();
        assert_eq!((v["task"].as_str(), v["continued_by"].as_str(), v["by"].as_str()), (Some("261205-redT"), Some("nightwatch"), Some("nightwatch")), "{v}");
        assert!(v["recorded"].as_str().unwrap().starts_with("nightwatch continued 261205-redT: the next round runs from the work the stopped one left, "), "{}", v["recorded"]);
        assert_eq!(continuing.continued().len(), 3);

        let mut persons = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made());
        persons.continuing = continuing.clone();
        let v = persons.run(&BotActionArgs::Continue { task: "261205-stpT".into() }).await.unwrap();
        assert_eq!((v["by"].as_str(), v["continued_by"].as_str()), (Some("nightwatch"), Some("nightwatch")), "{}", v);
        assert_eq!(continuing.continued().len(), 4);

        let mut tools_ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        tools_ctx.continuing = continuing.clone();
        let tools = bot_action_tools(tools_ctx);
        let ok = call_async(&tools[0], json!({"action": "continue", "task": "261205-stpT"})).await.unwrap();
        assert_eq!((ok.details["action"].as_str(), ok.details["continued_by"].as_str()), (Some("continue"), Some("nightwatch")));

        let all = lines(&f, &f.nightwatch).await;
        assert_eq!(all.len(), 5, "{all:?}");
        assert!(all.iter().all(|l| l.starts_with("nightwatch continued 261205-") && ends_with_clock(l)), "{all:?}");
        assert!(f.store.activities_of("261205-stpT").unwrap().len() == 2 && f.store.activities_of("261205-rbsT").unwrap().len() == 6 && f.store.activities_of("261205-redT").unwrap().len() == 3, "the task's rows are the run's to write, not the action's");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn continue_is_refused_by_name_and_nothing_is_written() {
        let f = bot_fixture("session-tools-bot-continue-refusals");
        let continuing = ContinuingDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.continuing = continuing.clone();
        let forbidden = axum::http::StatusCode::FORBIDDEN;
        let conflict = axum::http::StatusCode::CONFLICT;
        let go = |task: &str| BotActionArgs::Continue { task: task.into() };
        refused_fault(ctx.run(&go("261205-othR")).await.unwrap_err(), forbidden, "task-owned-by-another-bot", &["continue refused", "the owner is watcher; a bot acts only on its own tasks"]);
        refused_fault(ctx.run(&go("261205-pErS")).await.unwrap_err(), forbidden, "task-owned-by-nobody", &["continue refused", "261205-pErS is a person's task", "the owner is nobody; a bot acts only on its own tasks"]);
        refused_fault(ctx.run(&go("261205-othP")).await.unwrap_err(), forbidden, "task-in-another-project", &["continue refused"]);
        refused_fault(ctx.run(&go("261205-cloB")).await.unwrap_err(), conflict, "task-closed", &["261205-cloB is already closed (canceled)"]);
        refused_fault(ctx.run(&go("261205-mRgW")).await.unwrap_err(), forbidden, "merge-ticket-owned-by-another-bot", &["continue refused: merge ticket 261205-mRgW is owned by bot watcher; bot nightwatch may not continue it"]);
        refused_fault(ctx.run(&go("261205-mRgP")).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["continue refused: merge ticket 261205-mRgP is a person's now, not bot nightwatch's to keep; bot nightwatch may not continue it"]);
        rows(&f.store, "261205-mErG", &[("verify:tests:app", None, Value::Null)]);
        refused_fault(ctx.run(&go("261205-mErG")).await.unwrap_err(), conflict, "task-not-waiting-for-approval", &["cannot continue task 261205-mErG: its verification verify:tests:app is running, so there is nothing to continue"]);
        refused_fault(ctx.run(&go("261205-ownT")).await.unwrap_err(), conflict, "task-not-stopped", &["cannot continue task 261205-ownT: nothing is waiting to be continued; no round of the task has stopped at a wait"]);
        refused_fault(ctx.run(&go("261205-clnT")).await.unwrap_err(), conflict, "task-not-stopped", &[crate::api::NOT_STOPPED_AT_APPROVAL]);
        refused_fault(ctx.run(&go("261205-runT")).await.unwrap_err(), conflict, "task-not-waiting-for-approval", &["cannot continue task 261205-runT: a round of the task is already running (round 1: agent), so there is nothing to continue"]);
        refused_fault(ctx.run(&go("261205-nOnE")).await.unwrap_err(), axum::http::StatusCode::NOT_FOUND, "task-not-found", &["261205-nOnE"]);
        let chat = action_ctx(&f, &f.person, RoundStarter::Person, LandDouble::made());
        refused_fault(chat.run(&go("261205-stpT")).await.unwrap_err(), forbidden, "bot-action-not-a-bot", &["261205-p3rs is not a bot session"]);
        assert!(continuing.continued().is_empty(), "nothing reached the run");
        assert!(lines(&f, &f.nightwatch).await.is_empty() && lines(&f, &f.person).await.is_empty(), "a refusal records nothing");
        assert!(ctx.events.after(0).is_empty(), "a refusal feeds no event");
        for (id, n) in [("261205-stpT", 2), ("261205-ownT", 0), ("261205-clnT", 4), ("261205-runT", 1), ("261205-rbsT", 6), ("261205-redT", 3), ("261205-mErG", 1), ("261205-mrG2", 0), ("261205-mrG3", 0), ("261205-mRgW", 0), ("261205-mRgP", 0)] {
            assert_eq!(f.store.activities_of(id).unwrap().len(), n, "{id}: no row was added");
        }

        for runs in [ContinuingDouble::quiet(), ContinuingDouble::saying("261205-redT", crate::types::WaitKind::Approval)] {
            let mut older = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
            older.continuing = runs.clone();
            refused_fault(older.run(&go("261205-redT")).await.unwrap_err(), conflict, "task-not-stopped", &[crate::api::NOT_STOPPED_AT_APPROVAL]);
            assert!(runs.continued().is_empty(), "nothing reached the run");
        }
        assert!(lines(&f, &f.nightwatch).await.is_empty(), "a refusal records nothing");

        let said = "cannot continue task 261205-stpT: the task is running, not waiting for approval";
        let mut late = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        late.continuing = ContinuingDouble::refusing("task-not-waiting-for-approval", said);
        let r = late.run(&go("261205-stpT")).await.unwrap_err();
        assert_eq!((r.status, r.code), (conflict, "task-not-waiting-for-approval"), "{}", r.message);
        assert!(r.message.contains(said), "{}", r.message);
        assert!(lines(&f, &f.nightwatch).await.is_empty(), "a refusal records nothing");

        let mut tools_ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        tools_ctx.continuing = continuing.clone();
        let tools = bot_action_tools(tools_ctx);
        let e = call_async(&tools[0], json!({"action": "continue", "task": "261205-othR"})).await.unwrap_err().to_string();
        assert!(e.contains("task-owned-by-another-bot: continue refused: task 261205-othR is owned by bot watcher: the owner is watcher; a bot acts only on its own tasks"), "{e}");
        assert!(continuing.continued().is_empty());
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn continue_starts_one_more_round_at_the_wait_after_a_red_landing_and_approve_is_refused_while_red() {
        use crate::types::WaitKind;
        let f = bot_fixture("session-tools-bot-red-landing");
        let continuing = ContinuingDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.continuing = continuing.clone();
        let signing = SigningDouble::made();
        ctx.signing = signing.clone();
        for (id, rows, red) in [("261205-lndT", 7, "tests:app (red)"), ("261205-rndT", 13, "tests:app (red)"), ("261205-agnT", 15, "tests:app (error)")] {
            let acts = f.store.activities_of(id).unwrap();
            assert_eq!(crate::api::waiting_for(&acts, None), Some(WaitKind::Rework), "{id}: the rows alone say the wait follows a red landing, with the landing's rows only, with the round that ran before the landing in the same stretch, or with the red before the approval that retried the landing");
            assert_eq!(crate::api::waiting_for(&acts, Some(WaitKind::Approval)), Some(WaitKind::Rework), "{id}: an execution that began before the rule calls it an approval wait; the rows win");

            let r = ctx.run(&BotActionArgs::Approve { task: id.into() }).await.unwrap_err();
            refused_fault(r, axum::http::StatusCode::CONFLICT, "verification-still-red", &[red, crate::api::CHECKS_STILL_RED, "continue it (bot_action continue)"]);
            assert!(signing.signed().is_empty(), "{id}: nothing reached the gate");

            let v = ctx.run(&BotActionArgs::Continue { task: id.into() }).await.unwrap();
            assert_eq!((v["action"].as_str(), v["task"].as_str(), v["continued_by"].as_str(), v["by"].as_str()), (Some("continue"), Some(id), Some("nightwatch"), Some("nightwatch")), "{id}: {v}");
            let line = v["recorded"].as_str().unwrap();
            assert!(line.starts_with(&format!("nightwatch continued {id}: ")) && ends_with_clock(line), "{line}");
            assert_eq!(f.store.activities_of(id).unwrap().len(), rows, "{id}: the task's rows are the run's to write, not the action's");

            for who in ["nightwatch", "host"] {
                crate::api::continue_refusal(&f.store, id, who, Some(WaitKind::Approval)).unwrap_or_else(|e| panic!("{id}, {who}: {:?}", e.message));
                crate::api::continue_refusal(&f.store, id, who, None).unwrap_or_else(|e| panic!("{id}, {who}, the run says nothing: {:?}", e.message));
                let e = crate::api::decision_refusal(id, "approve", crate::api::waiting_for(&acts, Some(WaitKind::Approval))).expect("nothing lands on an approve while red");
                assert!(e.message.contains("continue it (POST /v1/tasks/{id}/continue)") && !e.message.contains("hand_over"), "{id}, {who}: {}", e.message);
            }
        }
        assert_eq!(continuing.continued(), vec![("261205-lndT".to_owned(), "nightwatch".to_owned()), ("261205-rndT".to_owned(), "nightwatch".to_owned()), ("261205-agnT".to_owned(), "nightwatch".to_owned())], "the person's call, handed the bot as its actor");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn the_continue_refusal_reads_the_task_rows_like_the_gate() {
        use crate::types::WaitKind;
        let f = bot_fixture("session-tools-bot-continue-rows");
        let words = the_runs_words();
        let word = |id: &str| words.get(id).copied();
        for id in ["261205-stpT", "261205-rbsT", "261205-redT", "261205-lndT", "261205-rndT", "261205-agnT"] {
            crate::api::continue_refusal(&f.store, id, "nightwatch", word(id)).unwrap_or_else(|e| panic!("{id}: {:?}", e.message));
        }
        let forbidden = axum::http::StatusCode::FORBIDDEN;
        let conflict = axum::http::StatusCode::CONFLICT;
        refused_fault(crate::api::continue_refusal(&f.store, "261205-othR", "nightwatch", Some(WaitKind::Round)).unwrap_err(), forbidden, "task-owned-by-another-bot", &["261205-othR is owned by bot watcher; nightwatch may not continue it"]);
        refused_fault(crate::api::continue_refusal(&f.store, "261205-pErS", "nightwatch", Some(WaitKind::Round)).unwrap_err(), forbidden, "task-owned-by-nobody", &["261205-pErS is owned by nobody; nightwatch may not continue it"]);
        crate::api::continue_refusal(&f.store, "261205-mErG", "nightwatch", Some(WaitKind::Round)).unwrap_or_else(|e| panic!("the bot that keeps the merge ticket continues it: {:?}", e.message));
        refused_fault(crate::api::continue_refusal(&f.store, "261205-mErG", "watcher", Some(WaitKind::Round)).unwrap_err(), forbidden, "merge-ticket-owned-by-another-bot", &["merge ticket 261205-mErG is owned by bot nightwatch; bot watcher may not continue it"]);
        refused_fault(crate::api::continue_refusal(&f.store, "261205-mRgP", "nightwatch", Some(WaitKind::Round)).unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["merge ticket 261205-mRgP is a person's now, not bot nightwatch's to keep; bot nightwatch may not continue it"]);
        refused_fault(crate::api::continue_refusal(&f.store, "261205-cloB", "nightwatch", Some(WaitKind::Round)).unwrap_err(), conflict, "task-closed", &["already closed"]);
        refused_fault(crate::api::continue_refusal(&f.store, "261205-ownT", "nightwatch", None).unwrap_err(), conflict, "task-not-stopped", &["nothing is waiting to be continued"]);
        crate::api::continue_refusal(&f.store, "261205-ownT", "nightwatch", Some(WaitKind::Round)).unwrap_or_else(|e| panic!("a wait whose approval row could not be opened is the run's to tell: {:?}", e.message));
        refused_fault(crate::api::continue_refusal(&f.store, "261205-clnT", "nightwatch", None).unwrap_err(), conflict, "task-not-stopped", &[crate::api::NOT_STOPPED_AT_APPROVAL]);
        refused_fault(crate::api::continue_refusal(&f.store, "261205-runT", "nightwatch", None).unwrap_err(), conflict, "task-not-waiting-for-approval", &["a round of the task is already running"]);
        refused_fault(crate::api::continue_refusal(&f.store, "261205-redT", "nightwatch", None).unwrap_err(), conflict, "task-not-stopped", &[crate::api::NOT_STOPPED_AT_APPROVAL]);
        refused_fault(crate::api::continue_refusal(&f.store, "261205-redT", "nightwatch", Some(WaitKind::Approval)).unwrap_err(), conflict, "task-not-stopped", &[crate::api::NOT_STOPPED_AT_APPROVAL]);
        refused_fault(crate::api::continue_refusal(&f.store, "261205-rbsT", "nightwatch", None).unwrap_err(), conflict, "task-not-stopped", &[crate::api::NOT_STOPPED_AT_APPROVAL]);
        refused_fault(crate::api::continue_refusal(&f.store, "261205-rbsT", "nightwatch", Some(WaitKind::Approval)).unwrap_err(), conflict, "task-not-stopped", &[crate::api::NOT_STOPPED_AT_APPROVAL]);
        for id in ["261205-stpT", "261205-rbsT", "261205-redT", "261205-lndT", "261205-rndT", "261205-agnT"] {
            crate::api::continue_refusal(&f.store, id, "host", word(id)).unwrap_or_else(|e| panic!("{id}: {:?}", e.message));
        }
        for (id, code, said) in [("261205-ownT", "task-not-stopped", "nothing is waiting to be continued"), ("261205-clnT", "task-not-stopped", crate::api::NOT_STOPPED_AT_APPROVAL), ("261205-runT", "task-not-waiting-for-approval", "a round of the task is already running")] {
            let e = crate::api::continue_refusal(&f.store, id, "host", word(id)).unwrap_err();
            assert_eq!(e.status, conflict, "{id}: {}", e.message);
            assert_eq!(e.code, code, "{id}: {}", e.message);
            assert!(e.message.contains(said), "{id}: {}", e.message);
        }
        for id in ["261205-ownT", "261205-runT", "261205-stpT", "261205-blkT", "261205-redT", "261205-clnT", "261205-rbsT", "261205-lndT", "261205-rndT", "261205-agnT"] {
            let acts = f.store.activities_of(id).unwrap();
            for said in [None, Some(WaitKind::Approval), Some(WaitKind::Round), Some(WaitKind::Rework), Some(WaitKind::Rebase)] {
                let wait = crate::api::waiting_for(&acts, said);
                let pre = crate::api::continue_refusal(&f.store, id, "nightwatch", said);
                match crate::api::decision_refusal(id, "continue", wait) {
                    None => pre.unwrap_or_else(|e| panic!("{id}, the run says {said:?}: the gate takes the continue, the pre-check refused: {:?}", e.message)),
                    Some(g) if wait.is_some() => assert_eq!(pre.expect_err("the gate refuses, so does the pre-check"), g, "{id}, the run says {said:?}"),
                    Some(_) => {
                        let e = pre.expect_err("nothing waits, in the words of nothing to continue");
                        assert!(matches!(e.code, "task-not-stopped" | "task-not-waiting-for-approval"), "{id}, the run says {said:?}: {}", e.message);
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_keeps_its_own_merge_ticket_it_continues_it_and_hands_it_to_a_person_who_may_take_it() {
        use crate::types::WaitKind;
        let f = bot_fixture("session-tools-bot-merge-ticket");
        let continuing = ContinuingDouble::saying("261205-mErG", WaitKind::Rework);
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.continuing = continuing.clone();
        let forbidden = axum::http::StatusCode::FORBIDDEN;
        let conflict = axum::http::StatusCode::CONFLICT;
        let go = |task: &str| BotActionArgs::Continue { task: task.into() };

        rows(&f.store, "261205-mErG", &[("verify:tests:app", Some("red"), json!({"verdict": "red"})), ("approval", None, Value::Null)]);
        let v = ctx.run(&go("261205-mErG")).await.unwrap();
        assert_eq!((v["action"].as_str(), v["task"].as_str(), v["continued_by"].as_str(), v["by"].as_str()), (Some("continue"), Some("261205-mErG"), Some("nightwatch"), Some("nightwatch")), "{v}");
        assert_eq!(v["view"]["approval"]["decision"], "continue", "the gate's answer, handed on as it is");
        assert!(v["line_error"].is_null(), "{v}");
        let line = v["recorded"].as_str().unwrap();
        assert!(line.starts_with("nightwatch continued merge ticket 261205-mErG: the ticket goes on from where it waited, ") && ends_with_clock(line), "{line}");
        assert_eq!(continuing.continued(), vec![("261205-mErG".to_owned(), "nightwatch".to_owned())], "the person's call, handed the bot as its actor");
        assert_eq!(f.store.task("261205-mErG").unwrap().unwrap().owner.as_deref(), Some("nightwatch"), "to continue is to keep: the ticket stays the bot's");
        assert_eq!(f.store.activities_of("261205-mErG").unwrap().len(), 2, "the ticket's rows are the run's to write, not the action's");
        assert!(ctx.events.after(0).is_empty(), "nothing on the ticket changed for a live view");
        assert!(crate::activities::signing_owner(&f.store.task("261205-mErG").unwrap().unwrap()).is_none(), "and the approval stays a person's");

        let mut tools_ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made());
        tools_ctx.continuing = continuing.clone();
        let tools = bot_action_tools(tools_ctx);
        let ok = call_async(&tools[0], json!({"action": "continue", "task": "261205-mErG"})).await.unwrap();
        assert_eq!((ok.details["action"].as_str(), ok.details["continued_by"].as_str(), ok.details["by"].as_str()), (Some("continue"), Some("nightwatch"), Some("nightwatch")), "its own decision, in any round");
        assert_eq!(continuing.continued().len(), 2);

        rows(
            &f.store,
            "261205-mErG",
            &[
                ("approval", Some("approved"), json!({"decision": "approve", "actor": "host"})),
                ("rebase", Some("rebased"), json!({"outcome": "rebased", "onto": "5dbcff2fe275e64e2cc2b5b9bd000ec323133313", "old_commit": "c1", "new_commit": "c2"})),
                ("verify:tests:app", None, Value::Null),
            ],
        );
        ctx.continuing = ContinuingDouble::quiet();
        refused_fault(ctx.run(&go("261205-mErG")).await.unwrap_err(), conflict, "task-not-waiting-for-approval", &["cannot continue task 261205-mErG: its verification verify:tests:app is running, so there is nothing to continue"]);
        assert_eq!(continuing.continued().len(), 2, "nothing reached the run while the ticket's verification runs");

        let why = "the red needs a decision only a person can make";
        let v = ctx.run(&BotActionArgs::HandOver { task: "261205-mErG".into(), reason: why.into() }).await.unwrap();
        assert_eq!((v["action"].as_str(), v["task"].as_str(), v["owner"].as_str(), v["by"].as_str(), v["why"].as_str()), (Some("hand_over"), Some("261205-mErG"), None, Some("nightwatch"), Some(why)), "{v}");
        assert_eq!(v["line"], format!("nightwatch gave this task back: {why}"));
        assert_eq!(v["lands_on"][0], "main", "handed back, it is still the ticket for the branch");
        let t = f.store.task("261205-mErG").unwrap().unwrap();
        assert_eq!((t.owner.clone(), t.workflow.as_str(), t.worktrees[0]["branch"].as_str()), (None, crate::types::MERGE_WORKFLOW_NAME, Some("main")), "a person's now; still the merge ticket for the branch");
        assert_eq!(crate::api::merge_owner_line(t.owner.as_deref()), "owner a person (approve: a person)");
        refused_fault(ctx.run(&go("261205-mErG")).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["261205-mErG is a person's now, not bot nightwatch's to keep; bot nightwatch may not continue it"]);
        refused_fault(ctx.run(&BotActionArgs::HandOver { task: "261205-mErG".into(), reason: "once more".into() }).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["bot nightwatch may not hand_over it"]);
        let owner_rows: Vec<_> = f.store.activities_of("261205-mErG").unwrap().into_iter().filter(|a| a.kind == "owner").collect();
        assert_eq!(owner_rows.len(), 1, "one owner row, the hand-back: {owner_rows:?}");

        let persons = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made());
        let v = persons.run(&BotActionArgs::GiveTaskBack { task: "261205-mrG2".into() }).await.unwrap();
        assert_eq!((v["action"].as_str(), v["task"].as_str(), v["owner"].as_str(), v["by"].as_str()), (Some("give_task_back"), Some("261205-mrG2"), None, Some("host")), "{}", v);
        assert_eq!(v["line"], "you took this back from nightwatch");
        assert_eq!(v["lands_on"][0], "main", "the ticket still merges into the project's branch");
        assert_eq!(f.store.task("261205-mrG2").unwrap().unwrap().workflow.as_str(), crate::types::MERGE_WORKFLOW_NAME, "taken, not undone: it is still the merge ticket");
        let woken = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        refused_fault(woken.run(&BotActionArgs::GiveTaskBack { task: "261205-mrG3".into() }).await.unwrap_err(), forbidden, "bot-action-needs-a-person", &["give_task_back refused for bot nightwatch"]);
        assert_eq!(f.store.task("261205-mrG3").unwrap().unwrap().owner.as_deref(), Some("nightwatch"), "a round the bot woke itself with does not give its ticket away");

        let all = lines(&f, &f.nightwatch).await;
        assert_eq!(all.len(), 4, "{all:?}");
        assert!(all[0].starts_with("nightwatch continued merge ticket 261205-mErG: ") && all[1].starts_with("nightwatch continued merge ticket 261205-mErG: "), "{all:?}");
        assert!(all[2].starts_with(&format!("nightwatch gave 261205-mErG back to a person: {why}, ")) && all[3].starts_with("host had nightwatch give 261205-mrG2 back, "), "{all:?}");
        assert!(all.iter().all(|l| ends_with_clock(l)), "{all:?}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_continues_its_merge_ticket_at_every_wait_the_merge_run_opens_on_the_bot() {
        use crate::types::WaitKind;
        let f = bot_fixture("session-tools-bot-merge-continue-waits");
        let conflict = axum::http::StatusCode::CONFLICT;
        let go = |task: &str| BotActionArgs::Continue { task: task.into() };
        let waits = [
            ("261205-mErG", WaitKind::Rework, "verification red on the merge candidate: tests:app (red); 5 fix task(s) were opened for the bot's branch and the candidate is still red"),
            ("261205-mrG2", WaitKind::Rebase, "cannot bring bot/nightwatch up to date (repository app): the worktree is dirty; the ticket cannot bring the branch up to date by itself"),
            ("261205-mrG3", WaitKind::Round, "the fix task 261205-fixT was opened for nightwatch but its run could not be started"),
        ];
        let says = waits.iter().map(|(id, kind, _)| ((*id).to_owned(), *kind)).collect();
        let continuing = Arc::new(ContinuingDouble { says, ..ContinuingDouble::default() });
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.continuing = continuing.clone();
        for (id, kind, reason) in waits {
            let act = f.store.start_activity(id, "approval", Some(1)).unwrap();
            f.store.set_activity_reason(act, Some(reason)).unwrap();
            let acts = f.store.activities_of(id).unwrap();
            assert_eq!(crate::api::waiting_for(&acts, Some(kind)), Some(kind), "{id}: the rows and the run's word agree on the wait");
            assert!(kind.continues() && kind.accepts("continue"), "{kind:?} is a wait a continue is the way on at");
            let before = continuing.continued().len();
            let v = ctx.run(&go(id)).await.unwrap();
            assert_eq!((v["action"].as_str(), v["task"].as_str(), v["continued_by"].as_str(), v["by"].as_str()), (Some("continue"), Some(id), Some("nightwatch"), Some("nightwatch")), "{id}, {kind:?}: {v}");
            assert_eq!(continuing.continued().len(), before + 1, "{id}: the decision reached the continue, in the bot's name, once");
            assert_eq!(continuing.continued().last(), Some(&(id.to_owned(), "nightwatch".to_owned())), "{id}");
            let line = v["recorded"].as_str().unwrap();
            assert!(line.starts_with(&format!("nightwatch continued merge ticket {id}: the ticket goes on from where it waited, ")) && ends_with_clock(line), "{line}");
        }
        assert_eq!(f.store.activities_of("261205-mErG").unwrap().len(), 1, "the ticket's rows are the run's to write, not the action's");

        for said in [ContinuingDouble::quiet(), ContinuingDouble::saying("261205-mrG2", WaitKind::Approval)] {
            ctx.continuing = said.clone();
            let r = ctx.run(&go("261205-mrG2")).await.unwrap_err();
            refused_fault(r, conflict, "task-not-stopped", &["cannot continue merge ticket 261205-mrG2: ", crate::api::MERGE_TICKET_WAITS_FOR_APPROVAL]);
            assert!(said.continued().is_empty(), "nothing reached the run at the approval wait");
        }
        let r = crate::api::continue_refusal(&f.store, "261205-mrG2", "host", Some(WaitKind::Approval)).unwrap_err();
        assert!(r.message.contains(crate::api::MERGE_TICKET_WAITS_FOR_APPROVAL) && !r.message.contains(crate::api::NOT_STOPPED_AT_APPROVAL), "the HTTP gate says the same: {}", r.message);
        assert!(lines(&f, &f.nightwatch).await.len() == 3, "one line per continue that ran, none for a refusal");
        let _ = std::fs::remove_dir_all(&f.d);
    }
