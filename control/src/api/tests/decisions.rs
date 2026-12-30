    use super::*;

    #[test]
    fn an_owner_change_is_refused_by_name_for_a_bot_a_stranger_a_closed_task_and_a_bot_caller() {
        let f = round_fixture("api-owner-refusals");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let mut loaded = crate::project::load_workspace(&ws).unwrap();
        a_bot_session(&f.store, "demo", "nightwatch", "251130-b0t1");
        a_bot_session(&f.store, "demo", "watcher", "251130-b0t2");
        f.store.insert_task(&an_owner_task("261204-ownT", Some("nightwatch"), None, "quickdev")).unwrap();

        for (id, owned) in [(f.task.as_str(), "owned by nobody"), ("261204-ownT", "owned by bot nightwatch")] {
            let r = owner_change_plan(&f.store, &loaded, id, "nightwatch", Some("watcher".into())).unwrap_err();
            assert_eq!((r.status, r.code), (StatusCode::FORBIDDEN, "owner-needs-a-person"));
            assert!(r.message.contains(owned), "{}", r.message);
            assert!(r.message.contains("only a person hands a task to a bot or takes it back"), "{}", r.message);
        }
        let r = owner_change_plan(&f.store, &loaded, "261204-ownT", "nightwatch", None).unwrap_err();
        assert_eq!(r.code, "owner-needs-a-person", "not even taking its own task back");

        let r = owner_change_plan(&f.store, &loaded, &f.task, "host", Some("ghost".into())).unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::NOT_FOUND, "bot-not-found"));
        assert!(r.message.contains("ghost") && r.message.contains("demo"), "{}", r.message);

        f.store.insert_task(&an_owner_task("261204-cl0S", None, Some("completed"), "quickdev")).unwrap();
        let r = owner_change_plan(&f.store, &loaded, "261204-cl0S", "host", Some("nightwatch".into())).unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::CONFLICT, "task-closed"));
        assert!(r.message.contains("reopen") && r.message.contains("sandbar task reopen 261204-cl0S"), "{}", r.message);
        assert!(r.message.contains("separate"), "reopen is named as a separate operation: {}", r.message);

        f.store.insert_task(&an_owner_task("261204-mErG", Some("nightwatch"), None, crate::types::MERGE_WORKFLOW_NAME)).unwrap();
        let r = owner_change_plan(&f.store, &loaded, "261204-mErG", "host", Some("watcher".into())).unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::CONFLICT, "merge-ticket-owner-is-its-branch"));
        assert!(r.message.contains("sandbar merge new"), "{}", r.message);
        assert!(r.message.contains("task 261204-mErG is a merge ticket for bot/nightwatch"), "{}", r.message);
        assert!(owner_change_plan(&f.store, &loaded, "261204-mErG", "host", None).unwrap().is_some(), "and to a person it goes: the bot that keeps it hands it over, or a person takes it");

        loaded.project.workflows.insert("landonly".into(), serde_json::from_value(json!({"definition": "builtin.land-only"})).unwrap());
        f.store.insert_task(&an_owner_task("261204-lAnd", None, None, "landonly")).unwrap();
        let r = owner_change_plan(&f.store, &loaded, "261204-lAnd", "host", Some("nightwatch".into())).unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::FORBIDDEN, "bot-lands-on-its-branch"));
        assert!(r.message.contains("bot/nightwatch"), "{}", r.message);

        assert_eq!(f.store.activities_of(&f.task).unwrap().iter().filter(|a| a.kind == "owner").count(), 0);
        assert!(owner_change_plan(&f.store, &loaded, &f.task, "host", Some("nightwatch".into())).unwrap().is_some(), "a person's hand-over is still allowed after the refusals");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn a_merge_ticket_goes_back_to_a_person_by_its_bots_hand_or_the_persons_and_to_nobody_else() {
        let f = round_fixture("api-merge-taken-by-a-person");
        let ws = f.repo.parent().unwrap().to_path_buf();
        let loaded = crate::project::load_workspace(&ws).unwrap();
        a_bot_session(&f.store, "demo", "nightwatch", "261207-b0t1");
        a_bot_session(&f.store, "demo", "watcher", "261207-b0t2");
        f.store.insert_task(&an_owner_task("261207-mErG", Some("nightwatch"), None, crate::types::MERGE_WORKFLOW_NAME)).unwrap();
        assert_eq!(merge_ticket_branch(&f.store.task("261207-mErG").unwrap().unwrap()), "bot/nightwatch", "a row that records no source names its owner's branch");
        f.store.set_worktrees("261207-mErG", &[json!({"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": "bot/nightwatch"})]).unwrap();
        let forbidden = StatusCode::FORBIDDEN;
        let conflict = StatusCode::CONFLICT;

        let why = "the red needs a decision only a person can make";
        let hand = hand_back_plan(&f.store, &loaded, "261207-mErG", "nightwatch", why).unwrap().expect("the bot that keeps the merge ticket hands it back");
        assert_eq!((hand.from.as_deref(), hand.to.as_ref(), hand.actor.as_str(), hand.why.as_deref()), (Some("nightwatch"), None, "nightwatch", Some(why)), "{}", hand.line);
        assert_eq!(hand.line, format!("nightwatch gave this task back: {why}"));
        let r = hand_back_plan(&f.store, &loaded, "261207-mErG", "watcher", why).unwrap_err();
        assert_eq!((r.status, r.code), (forbidden, "merge-ticket-owned-by-another-bot"), "{}", r.message);
        assert!(r.message.contains("merge ticket 261207-mErG is owned by bot nightwatch; bot watcher may not hand_over it"), "{}", r.message);
        let r = hand_back_plan(&f.store, &loaded, "261207-mErG", "nightwatch", "   ").unwrap_err();
        assert_eq!((r.status, r.code), (StatusCode::BAD_REQUEST, "task-refused"), "{}", r.message);

        let taken = owner_change_plan(&f.store, &loaded, "261207-mErG", "host", None).unwrap().expect("a person takes the merge ticket from its bot");
        assert_eq!((taken.from.as_deref(), taken.to.as_ref(), taken.actor.as_str(), taken.why.as_ref()), (Some("nightwatch"), None, "host", None), "{}", taken.line);
        assert_eq!(taken.line, "you took this back from nightwatch");
        assert_eq!(f.store.task("261207-mErG").unwrap().unwrap().owner.as_deref(), Some("nightwatch"), "a plan writes nothing");
        assert!(f.store.activities_of("261207-mErG").unwrap().is_empty());

        for (actor, to, status, code) in [
            ("host", Some("watcher".to_owned()), conflict, "merge-ticket-owner-is-its-branch"),
            ("host", Some("nightwatch".to_owned()), conflict, "merge-ticket-owner-is-its-branch"),
            ("nightwatch", None, forbidden, "owner-needs-a-person"),
            ("nightwatch", Some("nightwatch".to_owned()), forbidden, "owner-needs-a-person"),
        ] {
            let r = owner_change_plan(&f.store, &loaded, "261207-mErG", actor, to.clone()).unwrap_err();
            assert_eq!((r.status, r.code), (status, code), "{actor} -> {to:?}: {}", r.message);
            if code == "merge-ticket-owner-is-its-branch" {
                assert!(r.message.contains("not handed to a bot") && r.message.contains("sandbar merge new"), "{}", r.message);
                assert!(r.message.contains("is a merge ticket for bot/nightwatch"), "the branch is named, not read off an owner the ticket may no longer have: {}", r.message);
            }
        }

        let act = apply_owner_change(&f.store, &taken).unwrap();
        let t = f.store.task("261207-mErG").unwrap().unwrap();
        assert_eq!((t.owner.clone(), t.workflow.as_str()), (None, crate::types::MERGE_WORKFLOW_NAME), "the ticket stays a merge ticket; only who keeps it moved");
        let rows = f.store.activities_of("261207-mErG").unwrap();
        assert_eq!(rows.len(), 1, "one owner row: {rows:?}");
        assert_eq!((rows[0].id, rows[0].kind.as_str(), rows[0].status.as_deref()), (act, "owner", Some("changed")));
        assert_eq!(rows[0].result.as_ref().unwrap()["line"], "you took this back from nightwatch");
        assert!(owner_change_plan(&f.store, &loaded, "261207-mErG", "host", None).unwrap().is_none(), "already a person's: nothing changes");
        for keep in ["continue", "hand_over"] {
            let r = authorized_task(&f.store, "261207-mErG", "nightwatch", keep).unwrap_err();
            assert_eq!((r.status, r.code), (forbidden, "merge-ticket-needs-a-person"), "{keep}: {}", r.message);
            assert!(r.message.contains("merge ticket 261207-mErG is a person's now") && r.message.contains(&format!("bot nightwatch may not {keep} it")), "{}", r.message);
            assert!(!r.message.contains("owned by nobody") && !r.message.contains("no owner"), "the ticket is named as the person's, never as ownerless: {}", r.message);
            assert!(authorized_task(&f.store, "261207-mErG", "host", keep).is_ok(), "a person may act on it: {keep}");
        }
        let r = hand_back_plan(&f.store, &loaded, "261207-mErG", "nightwatch", why).unwrap_err();
        assert_eq!((r.status, r.code), (forbidden, "merge-ticket-needs-a-person"), "{}", r.message);
        assert!(authorized_task(&f.store, "261207-mErG", "host", "approve").is_ok(), "the approval was a person's all along");
        assert_eq!(merge_ticket_branch(&t), "bot/nightwatch", "handed over, the ticket still names the branch of the bot that kept it");
        let r = owner_change_plan(&f.store, &loaded, "261207-mErG", "host", Some("nightwatch".to_owned())).unwrap_err();
        assert!(r.message.contains("is a merge ticket for bot/nightwatch"), "and so does its refusal: {}", r.message);
        assert_eq!(f.store.activities_of("261207-mErG").unwrap().len(), 1, "the refusals and the no-op wrote nothing");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_merge_tickets_view_says_who_keeps_it_and_who_approves_it() {
        assert_eq!(merge_owner_line(Some("Orca")), "owner Orca (approve: a person)");
        assert_eq!(merge_owner_line(Some(" Orca ")), "owner Orca (approve: a person)", "the name is trimmed");
        assert_eq!(merge_owner_line(None), "owner a person (approve: a person)");
        assert_eq!(merge_owner_line(Some("  ")), "owner a person (approve: a person)", "a blank owner keeps nothing");
        let d = crate::test_dir("api-merge-owner-line");
        let store = Store::open(&d.join("home")).unwrap();
        let ticket = |owner: Option<&str>| TaskRow {
            id: "261207-mErG".into(), project: "demo".into(), created_by: owner.unwrap_or("host").into(), owner: owner.map(str::to_owned), created_at: crate::store::now(),
            tags: json!(["merge"]), title: "merge bot/Orca".into(), desc: "d".into(), spec_files: json!([]), model_overrides: Value::Null,
            workflow: crate::types::MERGE_WORKFLOW_NAME.into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": "bot/Orca"}]),
            rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        store.blocking().insert_task(&ticket(Some("Orca"))).await.unwrap();
        let state = a_quiet_api_state(&d, store.reopen().unwrap()).await;
        let v = merge_view(&state, &state.store.blocking().task("261207-mErG").await.unwrap().unwrap()).await;
        assert_eq!((v["owner"].clone(), v["owner_line"].clone()), (json!("Orca"), json!("owner Orca (approve: a person)")), "{v}");
        assert_eq!((v["branch"].as_str(), v["target"].as_str()), (Some("bot/Orca"), Some("main")), "the rest of the ticket's view is as it was");
        state.store.blocking().assign_owner("261207-mErG", None, &json!({"actor": "host", "from": "Orca", "to": null, "line": "you took this back from Orca"})).await.unwrap();
        let v = merge_view(&state, &state.store.blocking().task("261207-mErG").await.unwrap().unwrap()).await;
        assert_eq!((v["owner"].clone(), v["owner_line"].clone()), (Value::Null, json!("owner a person (approve: a person)")), "{v}");
        assert_eq!(v["branch"], "bot/Orca", "taken, it is still the ticket for the bot's branch");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_patch_body_names_the_owner_or_is_refused_with_the_shape() {
        assert_eq!(owner_asked(&json!({"owner": "nightwatch"})), Ok(Some("nightwatch".into())));
        assert_eq!(owner_asked(&json!({"owner": "  nightwatch  "})), Ok(Some("nightwatch".into())), "surrounding space is not part of a name");
        assert_eq!(owner_asked(&json!({"owner": null})), Ok(None), "null is the person taking the task back");
        assert!(owner_asked(&json!({})).unwrap_err().contains("changes the owner"), "a body with no owner is told the shape");
        assert!(owner_asked(&json!({"owner": ""})).unwrap_err().contains("bot's name"));
        assert!(owner_asked(&json!({"owner": "   "})).unwrap_err().contains("bot's name"));
        assert!(owner_asked(&json!({"owner": 5})).unwrap_err().contains("bot's name"));
        assert!(owner_asked(&json!({"owner": ["nightwatch"]})).unwrap_err().contains("bot's name"));
    }

    #[tokio::test]
    async fn an_approval_answers_202_at_once_with_the_in_progress_sentence() {
        let r = approval_in_progress(json!({"id": "t1", "state": "awaiting_ruling", "approval": {"required": true, "waiting": true}}));
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        let v = response_json(r).await;
        assert_eq!(v["id"], "t1");
        assert_eq!(v["state"], "awaiting_ruling");
        assert_eq!(v["message"], APPROVAL_IN_PROGRESS);
        assert!(v["message"].as_str().unwrap().contains("Landing is in progress"));
        assert!(v["message"].as_str().unwrap().contains("events"));
        assert!(v["message"].as_str().unwrap().contains("GET /v1/tasks/{id}"));
    }

    #[tokio::test]
    async fn an_approve_on_a_stalled_round_is_409_and_the_task_stays_open() {
        let stalled = json!({"state": "awaiting_ruling", "detail": "stalled for 300 s: no model call or tool result", "reds": [], "waiting_approval": true, "round_active": false, "waiting_for": "round"});
        let stall = "stalled for 300 s: no model call or tool result";
        let rows = vec![row(1, "agent", Some("failed"), json!({"status": "failed", "report": {"wait_reason": stall}})), row(2, "preserve_wip", Some("kept"), json!({})), row(3, "approval", None, Value::Null)];
        assert_eq!(waiting_for(&rows, said_by_run(Some(&stalled))), Some(WaitKind::Round));
        let e = decision_refusal("261203-l6S0", "approve", waiting_for(&rows, said_by_run(Some(&stalled)))).expect("an approve is refused on a stalled round");
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "task-not-reviewed"));
        assert_eq!(e.message, NOT_REVIEWED);
        assert!(e.message.contains("the agent round has not been reviewed: continue it (POST /v1/tasks/{id}/continue) or reject it"), "{}", e.message);

        let d = crate::test_dir("api-approve-stalled");
        let store = Store::open(&d.join("home")).unwrap();
        let id = "261203-l6S0".to_owned();
        store.insert_task(&TaskRow {
            id: id.clone(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()), worktrees: json!([]), rounds: 1, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        })
        .unwrap();
        let t = decision_precheck(store.blocking().task(&id).await.ok().flatten(), &id, "approve").expect("the task exists, is open and started");
        assert_eq!((t.0.id.as_str(), t.1.as_str()), (id.as_str(), "wf"));
        let decided = std::sync::Mutex::new(BTreeSet::new());
        assert!(claim(&decided, &id, "reject").is_ok(), "the refused approve claimed nothing");
        release(&decided, &id);
        assert_eq!(store.blocking().task(&id).await.unwrap().unwrap().close_state, None, "the task is still open");
        assert!(store.blocking().activities_of(&id).await.unwrap().is_empty(), "a refused approve writes no row");
        assert!(decision_refusal(&id, "continue", Some(WaitKind::Round)).is_none(), "a continue is the way on at a stalled round");
        assert!(decision_refusal(&id, "reject", Some(WaitKind::Round)).is_none(), "and a reject ends it");
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn an_approve_after_a_clean_review_is_accepted_and_a_continue_is_refused() {
        let clean = json!({"state": "awaiting_ruling", "detail": "waiting for approval", "reds": [], "waiting_approval": true, "round_active": false, "waiting_for": "approval"});
        let rows = clean_review_rows(1);
        assert_eq!(waiting_for(&rows, said_by_run(Some(&clean))), Some(WaitKind::Approval));
        assert!(decision_refusal("t1", "approve", waiting_for(&rows, said_by_run(Some(&clean)))).is_none(), "a clean review waits for the approve that lands");
        assert!(decision_refusal("t1", "reject", Some(WaitKind::Approval)).is_none());
        let e = decision_refusal("t1", "continue", Some(WaitKind::Approval)).expect("nothing stopped at the approval gate");
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "task-not-stopped"));
        assert_eq!(e.message, format!("cannot continue task t1: {NOT_STOPPED_AT_APPROVAL}"));

        let again = vec![row(1, "agent", Some("done"), json!({})), review_row(2, "done", 0), row(3, "approval", Some("approved"), json!({"decision": "approve"})), row(4, "rebase", Some("conflict"), json!({})), row(5, "approval", None, Value::Null)];
        let failed_landing = json!({"state": "awaiting_ruling", "detail": "rebase conflict", "waiting_approval": true, "waiting_for": "rebase"});
        assert_eq!(waiting_for(&again, said_by_run(Some(&failed_landing))), Some(WaitKind::Rebase));
        assert!(decision_refusal("t1", "continue", waiting_for(&again, said_by_run(Some(&failed_landing)))).is_none(), "continue starts the resolution round");
        let e = decision_refusal("t1", "approve", waiting_for(&again, said_by_run(Some(&failed_landing)))).expect("approve cannot land through the conflict");
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "landing-rebase-conflict"));
        assert_eq!(e.message, format!("cannot approve task t1: {REBASE_CONFLICT_NOT_APPROVAL}"));
        assert!(e.message.contains("rebase conflicts with main"), "{}", e.message);
        let older = json!({"state": "awaiting_ruling", "detail": "agent budget reached", "waiting_approval": true});
        assert_eq!(said_by_run(Some(&older)), None);
        let no_reviewer = vec![row(1, "agent", Some("done"), json!({})), row(2, "approval", None, Value::Null)];
        assert_eq!(waiting_for(&no_reviewer, said_by_run(Some(&older))), Some(WaitKind::Approval));
        assert!(decision_refusal("t1", "approve", waiting_for(&no_reviewer, said_by_run(Some(&older)))).is_none());
        let e = decision_refusal("t1", "continue", None).expect("nothing stopped on a run that says nothing");
        assert_eq!(e.code, "task-not-stopped", "{}", e.message);
        assert!(e.message.contains("does not say a round stopped"), "{}", e.message);
        for kind in [Some(WaitKind::Round), Some(WaitKind::Rework), Some(WaitKind::Approval), None] {
            assert!(decision_refusal("t1", "reject", kind).is_none(), "{kind:?}");
        }
        assert_eq!(said_by_run(None), None);
        assert_eq!(waiting_for(&[], None), None, "no rows and no word: nothing is known to wait");
        assert_eq!(waiting_for(&[], Some(WaitKind::Approval)), Some(WaitKind::Approval), "with no rows the run's word is all there is (the approval row could not be opened)");
    }

    #[test]
    fn a_wait_after_a_red_landing_is_a_rework_wait_whatever_the_run_calls_it() {
        let red_landing = vec![
            row(1, "agent", Some("done"), json!({})),
            row(2, "verify:control-tests", Some("green"), json!({"verdict": "green"})),
            review_row(3, "done", 0),
            row(4, "approval", Some("approved"), json!({"decision": "approve", "actor": "nightwatch"})),
            row(5, "rebase", Some("rebased"), json!({"outcome": "rebased", "onto": "main222"})),
            row(6, "verify:control-tests", Some("red"), json!({"verdict": "red", "reds": ["cli::doctor::tests::a_tool_script_runs_after_its_write"]})),
            wait(7),
        ];
        assert!(red_after_landing(&red_landing), "a red row after the landing's rebase, and no round in the wait");
        for said in [None, Some(WaitKind::Approval), Some(WaitKind::Rework)] {
            let kind = waiting_for(&red_landing, said);
            assert_eq!(kind, Some(WaitKind::Rework), "the run says {said:?}");
            assert!(decision_refusal("261205-NblY", "continue", kind).is_none(), "continue starts one more round, for a bot and for a person");
            assert!(decision_refusal("261205-NblY", "reject", kind).is_none());
            let e = decision_refusal("261205-NblY", "approve", kind).expect("nothing lands on an approve while a verification is red");
            assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "review-still-blocking"), "{said:?}");
            assert!(e.message.contains("a verification is still red") && e.message.contains("continue it (POST /v1/tasks/{id}/continue)"), "{}", e.message);
            assert!(!e.message.contains("hand_over"), "{}", e.message);
        }
        assert!(!CHECKS_STILL_RED.contains("hand_over") && CHECKS_STILL_RED.contains("continue it (bot_action continue)"), "{CHECKS_STILL_RED}");

        let after_a_continue = vec![
            row(1, "agent", Some("done"), json!({})),
            row(2, "verify:control-tests", Some("green"), json!({"verdict": "green"})),
            review_row(3, "done", 0),
            row(4, "approval", Some("approved"), json!({"decision": "approve", "actor": "nightwatch"})),
            row(5, "agent", Some("done"), json!({})),
            row(6, "verify:control-tests", Some("green"), json!({"verdict": "green"})),
            review_row(7, "done", 0),
            row(8, "rebase", Some("rebased"), json!({"outcome": "rebased", "onto": "main333"})),
            row(9, "verify:control-tests", Some("red"), json!({"verdict": "red", "reds": ["cli::doctor::tests::a_tool_script_runs_after_its_write"]})),
            wait(10),
        ];
        let no_gate_before = vec![
            row(1, "agent", Some("done"), json!({})),
            row(2, "verify:control-tests", Some("green"), json!({"verdict": "green"})),
            review_row(3, "done", 0),
            row(4, "rebase", Some("rebased"), json!({"outcome": "rebased", "onto": "main333"})),
            row(5, "verify:control-tests", Some("red"), json!({"verdict": "red", "reds": ["cli::doctor::tests::a_tool_script_runs_after_its_write"]})),
            wait(6),
        ];
        for rows in [&after_a_continue, &no_gate_before] {
            assert!(red_after_landing(rows), "a round before the landing does not make the red its own: {rows:?}");
            for said in [None, Some(WaitKind::Approval), Some(WaitKind::Rework)] {
                let kind = waiting_for(rows, said);
                assert_eq!(kind, Some(WaitKind::Rework), "the run says {said:?}");
                assert!(decision_refusal("261205-NblY", "continue", kind).is_none(), "continue starts one more round, for a bot and for a person");
                let e = decision_refusal("261205-NblY", "approve", kind).expect("nothing lands on an approve while a verification is red");
                assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "review-still-blocking"), "{said:?}");
                assert!(e.message.contains("a verification is still red") && e.message.contains("continue it (POST /v1/tasks/{id}/continue)"), "{}", e.message);
                assert!(!e.message.contains("hand_over"), "{}", e.message);
            }
            assert_eq!(waiting_for(rows, Some(WaitKind::Rebase)), Some(WaitKind::Rebase), "a new execution's rebase word still wins: the run knows a conflict's wait");
        }
        let merge_candidate_with_its_round = vec![row(1, "agent", Some("done"), json!({})), row(2, "verify:gateway-tests", Some("red"), json!({})), wait(3)];
        assert!(!red_after_landing(&merge_candidate_with_its_round), "no landing's rebase behind it: a merge ticket's red candidate with its round in the stretch");
        assert_eq!(waiting_for(&merge_candidate_with_its_round, Some(WaitKind::Approval)), Some(WaitKind::Approval), "and keeps the wait it always had");

        let mut conflict_after_red = red_landing[..6].to_vec();
        conflict_after_red.push(row(7, "rebase", Some("conflict"), json!({"outcome": "conflict"})));
        conflict_after_red.push(wait(8));
        assert_eq!(waiting_for(&conflict_after_red, Some(WaitKind::Rebase)), Some(WaitKind::Rebase), "a conflict after it is still the conflict's own wait");
        assert_eq!(waiting_for(&conflict_after_red, None), Some(WaitKind::Rework), "and only the run's word can tell the two apart");

        let mut stopped = red_landing[..6].to_vec();
        stopped.push(row(7, "agent", Some("failed"), json!({})));
        stopped.push(wait(8));
        assert_eq!(waiting_for(&stopped, Some(WaitKind::Approval)), Some(WaitKind::Round), "a round of its own in the wait is a stopped round, as before");

        let merge_candidate = vec![row(1, "verify:gateway-tests", Some("red"), json!({})), wait(2)];
        assert!(!red_after_landing(&merge_candidate), "a merge ticket's red candidate has no landing's rebase behind it");
        assert_eq!(waiting_for(&merge_candidate, Some(WaitKind::Approval)), Some(WaitKind::Approval), "and keeps the wait it always had");

        let stopped_after_a_continue = vec![
            row(4, "approval", Some("approved"), json!({"decision": "approve"})),
            row(8, "rebase", Some("rebased"), json!({"outcome": "rebased"})),
            row(9, "verify:control-tests", Some("red"), json!({"verdict": "red"})),
            row(10, "agent", Some("failed"), json!({})),
            wait(11),
        ];
        assert!(!red_after_landing(&stopped_after_a_continue), "a round after the last rebase is the round that waits, red or not before it");
        assert_eq!(waiting_for(&stopped_after_a_continue, Some(WaitKind::Approval)), Some(WaitKind::Round), "the continue resumes it, as at any stopped round");

        let refused_landing = vec![
            row(4, "approval", Some("approved"), json!({"decision": "approve"})),
            row(5, "rebase", Some("up-to-date"), json!({"outcome": "up-to-date"})),
            row(6, "land", Some("error"), json!({"error": "workspace is not clean"})),
            wait(7),
        ];
        assert!(!red_after_landing(&refused_landing), "a landing refusal with nothing red is the gate again");
        assert_eq!(waiting_for(&refused_landing, Some(WaitKind::Approval)), Some(WaitKind::Approval));

        let mut retried = red_landing.clone();
        retried.push(decided(8, "approve"));
        retried.push(row(9, "rebase", Some("up-to-date"), json!({"outcome": "up-to-date"})));
        retried.push(row(10, "verify:control-tests", Some("red"), json!({"verdict": "red"})));
        retried.push(wait(11));
        assert_eq!(waiting_for(&retried, Some(WaitKind::Approval)), Some(WaitKind::Rework), "the wait after a retried landing that went red again reads the same");
        assert!(!red_after_landing(&[]), "no rows, no wait");
        assert!(!red_after_landing(&red_landing[..6]), "no open approval row, no wait");
    }

    #[test]
    fn a_landing_retried_after_its_red_and_then_refused_still_waits_on_that_red() {
        let green = |id: i64, item: &str| row(id, item, Some("green"), json!({"verdict": "green"}));
        let nbly = vec![
            review_row(2450, "done", 0),
            row(2451, "rebase", Some("rebased"), json!({"outcome": "rebased", "onto": "5dbcff2"})),
            row(2452, "verify:control-tests", Some("red"), json!({"verdict": "red"})),
            green(2453, "verify:no-secrets"),
            green(2454, "verify:no-comments"),
            green(2455, "verify:frontmatter"),
            row(2456, "approval", Some("approved"), json!({"decision": "approve", "actor": "host"})),
            row(2457, "owner", Some("changed"), json!({"actor": "Orca", "to": null})),
            row(2458, "rebase", Some("up-to-date"), json!({"outcome": "up-to-date"})),
            row(2459, "verify:control-tests", Some("error"), json!({"error": "no receipt (workspace is not clean:\nM control/src/cli/doctor.rs)"})),
            row(2460, "verify:control-tests", Some("error"), json!({"error": "no receipt (workspace is not clean:\nM control/src/cli/doctor.rs)"})),
            green(2461, "verify:no-secrets"),
            green(2462, "verify:no-comments"),
            green(2463, "verify:frontmatter"),
            row(2464, "approval", Some("approved"), json!({"decision": "approve", "actor": "host"})),
            row(2465, "rebase", Some("error"), json!({})),
            row(2466, "rebase", Some("error"), json!({})),
            row(2467, "rebase", Some("error"), json!({})),
            wait(2468),
        ];
        assert_eq!(open_wait(&nbly), Some(18), "the wait is the rebase step's refusal");
        assert!(waiting_round(&nbly).is_none(), "the wait's own stretch holds that refusal only");
        assert!(red_after_landing(&nbly), "the red rows lie before the last approval, and no round ran since: the wait is still the red landing's");
        for said in [None, Some(WaitKind::Approval), Some(WaitKind::Rework)] {
            let kind = waiting_for(&nbly, said);
            assert_eq!(kind, Some(WaitKind::Rework), "the run says {said:?}");
            assert!(decision_refusal("261205-NblY", "continue", kind).is_none(), "continue is the way on, for a bot and for a person");
            assert!(decision_refusal("261205-NblY", "reject", kind).is_none());
            let e = decision_refusal("261205-NblY", "approve", kind).expect("nothing lands on an approve while a verification is red");
            assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "review-still-blocking"), "{said:?}");
            assert!(e.message.contains("a verification is still red") && e.message.contains("continue it (POST /v1/tasks/{id}/continue)"), "{}", e.message);
            assert!(!e.message.contains("hand_over"), "{}", e.message);
        }
        assert_eq!(red_items(&nbly), vec!["control-tests (error)".to_owned()], "the bot's own refusal names the same red, so the two refusals point the same way");
        assert_eq!(waiting_for(&nbly, Some(WaitKind::Rebase)), Some(WaitKind::Rebase), "a new execution's rebase word still wins first");

        let cleared = vec![
            row(4, "approval", Some("approved"), json!({"decision": "approve"})),
            row(5, "rebase", Some("rebased"), json!({"outcome": "rebased"})),
            row(6, "verify:control-tests", Some("red"), json!({"verdict": "red"})),
            row(7, "approval", Some("approved"), json!({"decision": "approve"})),
            row(8, "rebase", Some("up-to-date"), json!({"outcome": "up-to-date"})),
            row(9, "verify:control-tests", Some("green"), json!({"verdict": "green"})),
            row(10, "land", Some("error"), json!({"error": "workspace is not clean"})),
            wait(11),
        ];
        assert!(!red_after_landing(&cleared), "a red the retried landing cleared is not still red: the gate again, and an approve retries it");
        assert_eq!(waiting_for(&cleared, Some(WaitKind::Approval)), Some(WaitKind::Approval));
        assert!(red_items(&cleared).is_empty());

        let after_a_round = vec![
            row(4, "approval", Some("approved"), json!({"decision": "approve"})),
            row(5, "rebase", Some("rebased"), json!({"outcome": "rebased"})),
            row(6, "verify:control-tests", Some("red"), json!({"verdict": "red"})),
            row(7, "approval", Some("continued"), json!({"decision": "continue"})),
            row(8, "agent", Some("done"), json!({})),
            row(9, "verify:control-tests", Some("green"), json!({"verdict": "green"})),
            row(10, "rebase", Some("up-to-date"), json!({"outcome": "up-to-date"})),
            row(11, "land", Some("error"), json!({"error": "workspace is not clean"})),
            wait(12),
        ];
        assert!(!red_after_landing(&after_a_round), "the red of an earlier landing attempt does not outlive the round that ran after it");
        assert_eq!(waiting_for(&after_a_round, Some(WaitKind::Approval)), Some(WaitKind::Approval), "a landing refused after that round is the gate again");
    }

    #[tokio::test]
    async fn at_the_rework_limit_approve_is_refused_and_elsewhere_nothing_is_waiting() {
        let limit = json!({"state": "awaiting_ruling", "detail": "review still has blocking findings after 5 rounds", "waiting_approval": true, "waiting_for": "rework"});
        let rows = vec![row(1, "agent", Some("done"), json!({})), review_row(2, "done", 1), row(3, "approval", None, Value::Null)];
        assert_eq!(waiting_for(&rows, said_by_run(Some(&limit))), Some(WaitKind::Rework));
        let e = decision_refusal("t9", "approve", Some(WaitKind::Rework)).expect("a blocking review is not approved");
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "review-still-blocking"));
        assert_eq!(e.message, REVIEW_STILL_BLOCKING);
        assert!(decision_refusal("t9", "continue", Some(WaitKind::Rework)).is_none(), "one more rework round is the way on");
        assert!(decision_refusal("t9", "reject", Some(WaitKind::Rework)).is_none());

        for state in ["running", "verifying", "rework", "closed"] {
            assert_eq!(not_waiting_refusal("t9", "continue", state, true).status, StatusCode::CONFLICT, "{state}");
            assert_eq!(not_waiting_refusal("t9", "approve", state, false).status, StatusCode::CONFLICT, "{state}");
        }
    }

    #[tokio::test]
    async fn a_refusal_known_from_the_task_row_is_synchronous() {
        let missing = decision_precheck(None, "t1", "approve").err().unwrap();
        assert_eq!((missing.status, missing.code), (StatusCode::NOT_FOUND, "task-not-found"));
        let body = response_json(missing.response()).await;
        assert_eq!((body["error"].as_str(), body["message"].as_str()), (Some("task-not-found"), Some("task \"t1\" does not exist")));

        let closed = decision_precheck(Some(decision_task("t1", Some("completed"), Some("wf"))), "t1", "approve").err().unwrap();
        assert_eq!((closed.status, closed.code), (StatusCode::CONFLICT, "task-closed"));

        let unstarted = decision_precheck(Some(decision_task("t2", None, None)), "t2", "approve").err().unwrap();
        assert_eq!((unstarted.status, unstarted.code), (StatusCode::CONFLICT, "task-not-started"));

        let not_waiting = not_waiting_refusal("t3", "approve", "verifying", true);
        assert_eq!((not_waiting.status, not_waiting.code), (StatusCode::CONFLICT, "task-not-waiting-for-approval"));
    }

    #[test]
    fn the_decision_slot_accepts_one_caller_and_refuses_the_loser() {
        let decided = std::sync::Mutex::new(BTreeSet::new());
        assert!(claim(&decided, "t1", "approve").is_ok(), "the first decision wins");
        let loser = claim(&decided, "t1", "reject").unwrap_err();
        assert!(loser.contains("already under way"), "{loser}");
        assert_eq!(err(StatusCode::CONFLICT, "task-already-decided", loser).status(), StatusCode::CONFLICT);
        release(&decided, "t1");
        assert!(claim(&decided, "t1", "cancel").is_ok(), "a released slot can be taken by a later decision");
    }

    #[test]
    fn the_decision_is_read_from_the_approval_row_and_a_cancel_from_the_close_row() {
        let approval = crate::store::ActivityRow { id: 1, task_id: "t".into(), kind: "approval".into(), round: Some(1), started_at: String::new(), elapsed_s: Some(0.0), tokens: None, turns: None, status: Some("approved".into()), result: Some(json!({"decision": "approve", "actor": "cli"})), attempts: None, reason: None, attempt: Some(1) };
        assert_eq!(decision_from_activities(&[approval.clone()]), (Some("approve".into()), Some("cli".into())));

        let old = crate::store::ActivityRow { result: Some(json!({"decision": "reject"})), ..approval.clone() };
        assert_eq!(decision_from_activities(&[old]), (Some("reject".into()), None), "an old decision has no actor, never a guessed one");

        let close = crate::store::ActivityRow { id: 2, kind: "close".into(), status: Some("canceled".into()), result: Some(json!({"close_state": "canceled", "actor": "ui"})), ..approval.clone() };
        assert_eq!(decision_from_activities(&[approval.clone(), close.clone()]), (Some("cancel".into()), Some("ui".into())), "a later cancel is the decision that counts");
        assert_eq!(decision_from_activities(&[close]), (Some("cancel".into()), Some("ui".into())));
        assert_eq!(decision_from_activities(&[]), (None, None));
    }
