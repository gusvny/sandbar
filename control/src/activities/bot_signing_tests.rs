    use super::*;

    fn a_task(store: &Store, id: &str, owner: Option<&str>, workflow: &str, close: Option<&str>) -> crate::store::TaskRow {
        a_task_on(store, id, owner, workflow, close, owner.map(crate::types::bot_branch).as_deref().unwrap_or("main"))
    }

    fn a_task_on(store: &Store, id: &str, owner: Option<&str>, workflow: &str, close: Option<&str>, branch: &str) -> crate::store::TaskRow {
        let t = crate::store::TaskRow {
            id: id.into(), project: "demo".into(), created_by: owner.unwrap_or("host").into(), owner: owner.map(str::to_owned), created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: workflow.into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": branch, "base_commit": "b", "commit": null}]),
            rounds: 1, close_state: close.map(str::to_owned), modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        store.insert_task(&t).unwrap();
        t
    }

    fn gate_rows(store: &Store, id: &str) {
        let agent = store.start_activity(id, "agent", Some(1)).unwrap();
        store.finish_activity(agent, 1.0, "done", None, None).unwrap();
        let verify = store.start_activity(id, "verify:control-tests:sandbar", Some(1)).unwrap();
        store.finish_activity(verify, 1.0, "green", None, None).unwrap();
        store.set_activity_result(verify, &json!({"verdict": "green", "repo": "sandbar"})).unwrap();
        let review = store.start_activity(id, "review", Some(1)).unwrap();
        store.finish_activity(review, 1.0, "done", None, None).unwrap();
        store.set_activity_result(review, &json!({"kind": "review", "status": "done", "blocking": 0, "findings": []})).unwrap();
    }

    fn ctx_of(d: &Path, store: &Store) -> Ctx {
        Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.to_path_buf() }
    }

    #[test]
    fn a_bots_clean_task_is_signed_in_its_own_name_with_one_decided_row_and_no_wait() {
        let d = crate::test_dir("bot-signing");
        let store = Store::open(&d.join("home")).unwrap();
        a_task(&store, "261205-sgnT", Some("nightwatch"), "quickdev", None);
        gate_rows(&store, "261205-sgnT");
        let ctx = ctx_of(&d, &store);
        let input = SigningIn { task: "261205-sgnT".into(), verifications: vec![("control-tests".into(), "sandbar".into(), "green".into())] };
        let out = sign_as_owner(&ctx, &input).unwrap();
        assert_eq!((out.signed_by.as_deref(), out.lands_on_bot_branch), (Some("nightwatch"), true), "the bot signs, and the gate knows the task lands on a bot branch");
        let acts = store.activities_of("261205-sgnT").unwrap();
        let approvals: Vec<_> = acts.iter().filter(|a| a.kind == "approval").collect();
        assert_eq!(approvals.len(), 1, "one approval row");
        let a = approvals[0];
        assert_eq!(out.activity_id, Some(a.id));
        assert_eq!((a.status.as_deref(), a.elapsed_s, a.round, a.attempt), (Some("approved"), Some(0.0), Some(1), Some(1)), "the row is decided the moment it exists");
        let r = a.result.as_ref().unwrap();
        assert_eq!((r["decision"].as_str(), r["actor"].as_str(), r["reason"].clone()), (Some("approve"), Some("nightwatch"), Value::Null));
        assert!(r.get("verifications").is_none(), "the row is the decision alone, as a person's approve row is: {r}");
        assert_eq!(approved_by(&acts).as_deref(), Some("nightwatch"), "the history signs with the bot's name");
        assert_eq!(landing_target(&store, "261205-sgnT", "app", "main"), "bot/nightwatch", "a bot's signed task lands on its own branch");
        assert_eq!(crate::api::waiting_for(&acts, None), None, "no wait was opened: the task never waited");
        assert_eq!(crate::api::decision_from_activities(&acts), (Some("approve".to_owned()), Some("nightwatch".to_owned())), "the task view's decision is the bot's");
        let events = ctx.events.after(0);
        assert_eq!(events.len(), 1, "the person's `approved` event, once: {events:?}");
        assert_eq!((events[0].kind.as_str(), events[0].change["actor"].as_str(), events[0].change["activity_id"].as_i64()), ("approved", Some("nightwatch"), Some(a.id)));
        assert_eq!(events[0].change["verifications"][0]["id"], "control-tests", "the event says what was green when the bot signed");

        let again = sign_as_owner(&ctx, &input).unwrap();
        assert_eq!(again, out);
        assert_eq!(store.activities_of("261205-sgnT").unwrap().iter().filter(|x| x.kind == "approval").count(), 1, "no second row");
        assert_eq!(ctx.events.after(0).len(), 1, "and no second event");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_persons_task_a_closed_task_and_a_merge_ticket_are_signed_by_nobody() {
        let d = crate::test_dir("bot-signing-nobody");
        let store = Store::open(&d.join("home")).unwrap();
        let person = a_task(&store, "261205-pErS", None, "quickdev", None);
        let closed = a_task(&store, "261205-cloB", Some("nightwatch"), "quickdev", Some("canceled"));
        let merge = a_task_on(&store, "261205-mErG", Some("nightwatch"), crate::types::MERGE_WORKFLOW_NAME, None, "main");
        for id in ["261205-pErS", "261205-cloB", "261205-mErG"] {
            gate_rows(&store, id);
        }
        assert_eq!((signing_owner(&person), signing_owner(&closed), signing_owner(&merge)), (None, None, None));
        let ctx = ctx_of(&d, &store);
        for (id, bot_branch) in [("261205-pErS", false), ("261205-cloB", true), ("261205-mErG", false)] {
            let out = sign_as_owner(&ctx, &SigningIn { task: id.into(), verifications: Vec::new() }).unwrap();
            assert_eq!((out.signed_by, out.activity_id, out.lands_on_bot_branch), (None, None, bot_branch), "{id}");
            assert_eq!(store.activities_of(id).unwrap().iter().filter(|a| a.kind == "approval").count(), 0, "{id}: no approval row");
            assert_eq!(approved_by(&store.activities_of(id).unwrap()), None, "{id}: nobody signed");
        }
        assert!(ctx.events.after(0).is_empty(), "no event");
        assert_eq!(landing_target(&store, "261205-pErS", "app", "main"), "main", "a person's task keeps the project's branch");
        let mut blank = person.clone();
        blank.owner = Some("  ".into());
        assert_eq!(signing_owner(&blank), None);
        assert_eq!(signing_owner(&a_task(&store, "261205-ownB", Some("watcher"), "quickdev", None)), Some("watcher"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_task_a_bot_created_and_then_handed_back_is_signed_by_nobody_and_needs_no_gate() {
        let d = crate::test_dir("bot-signing-handed-back");
        let store = Store::open(&d.join("home")).unwrap();
        let opened = a_task(&store, "261205-hAnD", Some("nightwatch"), "quickdev", None);
        store.assign_owner("261205-hAnD", None, &json!({"actor": "nightwatch", "from": "nightwatch", "to": null, "line": "nightwatch gave this task back: a question"})).unwrap();
        let handed_back = store.task("261205-hAnD").unwrap().unwrap();
        assert_eq!((handed_back.created_by.as_str(), handed_back.owner.as_deref()), ("nightwatch", None), "the bot opened it; the person has it now");
        assert_eq!(handed_back.worktrees, opened.worktrees, "the hand-back leaves the landing target on the row");
        assert_eq!(signing_owner(&handed_back), None, "created_by is the bot's, but ownership is what signs");
        let ctx = ctx_of(&d, &store);
        let out = sign_as_owner(&ctx, &SigningIn { task: "261205-hAnD".into(), verifications: Vec::new() }).unwrap();
        assert_eq!((out.signed_by, out.activity_id, out.lands_on_bot_branch), (None, None, true), "nobody signs any more, and no person's gate stands where it lands");
        assert_eq!(store.activities_of("261205-hAnD").unwrap().iter().filter(|a| a.kind == "approval").count(), 0, "no approval row");
        assert_eq!(approved_by(&store.activities_of("261205-hAnD").unwrap()), None, "nobody signed");
        assert_eq!(landing_target(&store, "261205-hAnD", "app", "main"), "bot/nightwatch", "a handed-back task keeps its bot's branch");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_bot_signs_a_main_landing_task_it_owns_and_nobody_signs_one_nobody_owns() {
        let d = crate::test_dir("bot-signing-project-branch");
        let store = Store::open(&d.join("home")).unwrap();
        let taken = a_task_on(&store, "261205-tAKE", Some("nightwatch"), "quickdev", None, "main");
        gate_rows(&store, "261205-tAKE");
        assert_eq!(lands_on_a_bot_branch(&taken), false, "the task lands on the project's branch");
        assert_eq!(signing_owner(&taken), Some("nightwatch"), "ownership is what signs, whatever branch the task lands on");
        let ctx = ctx_of(&d, &store);
        let input = SigningIn { task: "261205-tAKE".into(), verifications: vec![("control-tests".into(), "sandbar".into(), "green".into())] };
        let out = sign_as_owner(&ctx, &input).unwrap();
        assert_eq!((out.signed_by.as_deref(), out.lands_on_bot_branch), (Some("nightwatch"), false), "the bot signs, and the gate knows this is not a bot branch");
        let acts = store.activities_of("261205-tAKE").unwrap();
        assert_eq!(approved_by(&acts).as_deref(), Some("nightwatch"), "the history signs with the bot's name");
        let approvals: Vec<_> = acts.iter().filter(|a| a.kind == "approval").collect();
        assert_eq!(approvals.len(), 1, "one approval row, decided the moment it exists");
        assert_eq!((approvals[0].status.as_deref(), approvals[0].result.as_ref().unwrap()["actor"].as_str()), (Some("approved"), Some("nightwatch")));
        assert_eq!(landing_target(&store, "261205-tAKE", "app", "bot/nightwatch"), "main", "the signature moves nothing: the task lands where it was opened");
        let reached = crate::api::bot_sign_refusal(&store, "261205-tAKE", "nightwatch").unwrap_err();
        assert_eq!(reached.code, "task-not-waiting-for-approval", "the control plane already signed at the gate, so the bot's own approve is refused at the ordinary wait check, not for the branch: {}", reached.message);
        assert_eq!(crate::api::bot_sign_refusal(&store, "261205-tAKE", "watcher").unwrap_err().code, "task-owned-by-another-bot", "another bot's approve is refused by ownership, before any branch is read");

        let persons = a_task_on(&store, "261205-pErM", None, "quickdev", None, "main");
        gate_rows(&store, "261205-pErM");
        assert_eq!((signing_owner(&persons), lands_on_a_bot_branch(&persons)), (None, false));
        let out = sign_as_owner(&ctx, &SigningIn { task: "261205-pErM".into(), verifications: Vec::new() }).unwrap();
        assert_eq!((out.signed_by, out.activity_id, out.lands_on_bot_branch), (None, None, false));
        assert!(store.activities_of("261205-pErM").unwrap().iter().all(|a| a.kind != "approval"), "a person's task on main: the person's gate stands, and only the person approves");
        assert_eq!(crate::api::bot_sign_refusal(&store, "261205-pErM", "nightwatch").unwrap_err().code, "task-owned-by-nobody");

        let mut nowhere = a_task_on(&store, "261205-nowH", Some("nightwatch"), "quickdev", None, "main");
        nowhere.worktrees = json!([]);
        nowhere.id = "261205-nowW".into();
        store.insert_task(&nowhere).unwrap();
        let nowhere = store.task("261205-nowW").unwrap().unwrap();
        assert_eq!(signing_owner(&nowhere), None, "a task that lands nowhere has no landing to sign, at the gate or by hand");
        let gate = sign_as_owner(&ctx, &SigningIn { task: "261205-nowW".into(), verifications: Vec::new() }).unwrap();
        assert_eq!((gate.signed_by, gate.activity_id, gate.lands_on_bot_branch), (None, None, false), "the gate leaves it to a person, as the bot's own approve is refused");
        let refused = crate::api::bot_sign_refusal(&store, "261205-nowW", "nightwatch").unwrap_err();
        assert_eq!((refused.status, refused.code), (axum::http::StatusCode::FORBIDDEN, "landing-needs-a-person"));
        assert!(refused.message.contains("it lands nowhere"), "{}", refused.message);

        a_task(&store, "261205-ownC", Some("nightwatch"), "quickdev", None);
        gate_rows(&store, "261205-ownC");
        assert_eq!(crate::api::bot_sign_refusal(&store, "261205-ownC", "nightwatch").unwrap_err().code, "task-not-waiting-for-approval", "on its own branch the bot's approve reaches the ordinary wait check");
        let _ = std::fs::remove_dir_all(d);
    }
