    use super::*;

    #[tokio::test]
    async fn a_tool_call_inside_its_own_turn_writes_its_line_through_the_turn_s_writer() {
        let f = bot_fixture("session-tools-live-writer");
        let bot = a_session(&f.store, "demo", "261205-l1v3", "bot", Some("livewriter"));
        let info = crate::agent_runtime::SessionInfo::from(&bot);
        crate::sessions::ensure_session_transcript(&f.store, &f.data_dir, &info).await.unwrap();
        let row = f.store.session(&bot.id).unwrap().unwrap();
        let path = std::path::PathBuf::from(row.path.as_deref().expect("the session has a transcript"));
        let workspace = f.store.project_workspace("demo").unwrap();
        let storage = Arc::new(
            sandbar_agent::transcript::JsonlSessionStorage::load(
                sandbar_agent::transcript::transcript_fs(&workspace),
                &path.to_string_lossy(),
                Arc::new(sandbar_agent::transcript::SystemClock),
                Arc::new(sandbar_agent::transcript::DefaultIdGenerator::new()),
            )
            .await
            .unwrap(),
        );
        let live = sandbar_agent::transcript::HarnessSession::new(storage.clone(), None);
        let running = crate::sessions::running();
        let turn = running.claim(&bot.id, "demo").await.unwrap();
        turn.set_writer(&live);

        let ctx = action_ctx(&f, &bot, RoundStarter::Person, LandDouble::made());
        let v = ctx.run(&BotActionArgs::SetGoal { goal: "the line lands".into() }).await.unwrap();
        assert!(v["line_error"].is_null(), "the lease is the turn's own, not a conflict: {v}");
        assert_eq!(v["goal"], "the line lands");
        let line = v["recorded"].as_str().unwrap();
        assert!(line.starts_with("host had livewriter set its goal: the line lands, "), "{line}");
        assert_eq!(lines(&f, &bot).await, vec![line.to_owned()], "the line is in the turn's transcript, once");

        storage.release_writer_lease();
        running.release(&bot.id).await;
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn no_bot_action_removes_a_worktree_or_a_repository() {
        assert_eq!(BotActionArgs::ACTIONS.len(), 11, "the action list is the one below");
        for action in BotActionArgs::ACTIONS {
            assert!(!matches!(action, "remove" | "remove_worktree" | "close_repo" | "narrow"), "{action}: the set of worktrees only grows");
        }
    }

    #[test]
    fn the_bot_action_tool_is_one_discriminated_union_that_tells_the_model_so() {
        let f = bot_fixture("session-tools-bot-schema");
        let tools = bot_action_tools(action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made()));
        assert_eq!(tools.len(), 1, "one tool, not four");
        assert_eq!(tools[0].label(), "bot_action");
        assert_eq!(tools[0].execution_mode(), rpi_agent::ToolExecutionMode::Sequential, "one change at a time");
        let tool = tools[0].schema();
        assert_eq!(tool.name, "bot_action");
        let s = tool.parameters.as_value();
        assert_eq!(s["required"], json!(["action"]));
        assert_eq!(s["additionalProperties"], json!(false));
        assert_eq!(s["properties"]["action"]["enum"], json!(BotActionArgs::ACTIONS));
        let branches = s["oneOf"].as_array().expect("the union");
        assert_eq!(branches.len(), 11);
        let shape = |b: &Value| {
            (
                b["properties"]["action"]["const"].as_str().unwrap().to_owned(),
                b["required"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect::<Vec<_>>(),
                b["properties"].as_object().unwrap().keys().cloned().collect::<Vec<_>>(),
                b["additionalProperties"].clone(),
            )
        };
        let said: Vec<_> = branches.iter().map(shape).collect();
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            said,
            vec![
                ("set_goal".into(), strings(&["action", "goal"]), strings(&["action", "goal"]), json!(false)),
                ("take_task".into(), strings(&["action", "task"]), strings(&["action", "task"]), json!(false)),
                ("give_task_back".into(), strings(&["action", "task"]), strings(&["action", "task"]), json!(false)),
                ("land".into(), strings(&["action", "title", "description"]), strings(&["action", "title", "description", "workflow"]), json!(false)),
                ("approve".into(), strings(&["action", "task"]), strings(&["action", "task"]), json!(false)),
                ("hand_over".into(), strings(&["action", "task", "reason"]), strings(&["action", "task", "reason"]), json!(false)),
                ("cancel".into(), strings(&["action", "task"]), strings(&["action", "task"]), json!(false)),
                ("continue".into(), strings(&["action", "task"]), strings(&["action", "task"]), json!(false)),
                ("resolve_rebase".into(), strings(&["action", "task"]), strings(&["action", "task"]), json!(false)),
                ("front".into(), strings(&["action", "task"]), strings(&["action", "task"]), json!(false)),
                ("open_merge_ticket".into(), strings(&["action"]), strings(&["action", "jira"]), json!(false)),
            ],
            "each branch: the smallest possible fields, nothing else"
        );
        let described = BOT_ACTION_DESCRIPTION.lines().collect::<Vec<_>>();
        for action in BotActionArgs::ACTIONS {
            let at = described.iter().position(|l| l.starts_with(&format!("{action} "))).unwrap_or_else(|| panic!("{action}: a line of its own"));
            assert!(described[at].contains(": ") && !described[at].contains("Only when"), "{action} says what it does: {}", described[at]);
            if is_own(action) {
                assert!(described[at + 1].trim_start().starts_with("The bot's own decision, in any round"), "{action}: the next line says it is the bot's own decision: {}", described[at + 1]);
            } else {
                assert!(described[at + 1].trim_start().starts_with("Only when a person"), "{action}: the next line says it acts only on a person's instruction: {}", described[at + 1]);
            }
        }
        assert!(BOT_ACTION_DESCRIPTION.starts_with("Do what a person has just told this bot to do in conversation, and, on the tasks this bot owns and the branch they land on, the seven decisions a bot makes itself."));
        assert!(BOT_ACTION_DESCRIPTION.contains(RoundStarter::NOT_STARTED_BY_A_PERSON));
        assert!(BOT_ACTION_DESCRIPTION.contains("a bot never calls them on its own initiative"));
        assert!(BOT_ACTION_DESCRIPTION.contains("approve, hand_over, cancel, front, continue, resolve_rebase and open_merge_ticket are the bot's own decisions, in any round"));
        assert!(BOT_ACTION_DESCRIPTION.contains("as `POST /v1/tasks/{id}/front` does: it starts before the tasks it passed, its slot records the move with the bot as the actor"), "front names the route it shares and the record it writes");
        for words in [
            "open the merge ticket for this bot's own branch (bot/<name>) when the branch is ahead of the project's branch and no merge ticket for it is open, whether or not this bot's tasks are still running",
            "pins that tip as its candidate (the answer's `candidate` names it)",
            "a person approves that commit",
            "lands only after the ticket is approved or closed",
            "The bot's own decision, in any round: open it whenever the branch is worth merging as it stands; a person approves it.",
            "A task still in flight is no part of the candidate",
        ] {
            assert!(BOT_ACTION_DESCRIPTION.contains(words), "open_merge_ticket opens while tasks run and names its candidate: {words}");
        }
        assert!(
            !BOT_ACTION_DESCRIPTION.contains("no task of this bot on that branch is running") && !BOT_ACTION_DESCRIPTION.contains("nothing of yours is running"),
            "the rule that kept a busy bot from opening its ticket is gone from the tool's text"
        );
        let validate = |args: Value| {
            rpi_ai::validate_tool_arguments(
                tool,
                &rpi_ai::types::ToolCall { kind: Default::default(), id: "c".into(), name: "bot_action".into(), arguments: args, thought_signature: None, namespace: None, recorded: None },
            )
        };
        for good in [
            json!({"action": "set_goal", "goal": ""}),
            json!({"action": "take_task", "task": "261205-pErS"}),
            json!({"action": "give_task_back", "task": "261205-ownT"}),
            json!({"action": "land", "title": "t", "description": "d"}),
            json!({"action": "land", "title": "t", "description": "d", "workflow": "record"}),
            json!({"action": "approve", "task": "261205-clnT"}),
            json!({"action": "hand_over", "task": "261205-blkT", "reason": "a design decision"}),
            json!({"action": "cancel", "task": "261205-ownT"}),
            json!({"action": "continue", "task": "261205-stpT"}),
            json!({"action": "resolve_rebase", "task": "261205-ownT"}),
            json!({"action": "front", "task": "261205-ownT"}),
            json!({"action": "open_merge_ticket"}),
            json!({"action": "open_merge_ticket", "jira": "ABC-1"}),
        ] {
            assert!(validate(good.clone()).is_ok(), "{good}");
        }
        for bad in [
            json!({}),
            json!({"action": "explode"}),
            json!({"action": "set_goal"}),
            json!({"action": "set_goal", "task": "x"}),
            json!({"action": "set_goal", "goal": "x", "bot": "watcher"}),
            json!({"action": "land", "title": "t"}),
            json!({"action": "land", "title": "t", "description": "d", "goal": "x"}),
            json!({"action": "approve"}),
            json!({"action": "approve", "task": "261205-clnT", "reason": "x"}),
            json!({"action": "hand_over", "task": "261205-blkT"}),
            json!({"action": "hand_over", "task": "261205-blkT", "reason": ""}),
            json!({"action": "hand_over", "task": "261205-blkT", "goal": "x"}),
            json!({"action": "cancel"}),
            json!({"action": "cancel", "task": "261205-ownT", "reason": "x"}),
            json!({"action": "continue"}),
            json!({"action": "continue", "task": "261205-stpT", "reason": "x"}),
            json!({"action": "resolve_rebase"}),
            json!({"action": "resolve_rebase", "task": "261205-ownT", "goal": "x"}),
            json!({"action": "front"}),
            json!({"action": "front", "task": "261205-ownT", "reason": "x"}),
            json!({"action": "open_merge_ticket", "task": "261205-mErG"}),
            json!({"action": "open_merge_ticket", "bot": "watcher"}),
            json!({"action": "open_merge_ticket", "branch": "bot/watcher"}),
        ] {
            assert!(validate(bad.clone()).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_persons_round_sets_the_goal_takes_a_task_over_gives_one_back_and_lands() {
        let f = bot_fixture("session-tools-bot-allowed");
        let land = LandDouble::made();
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Person, land.clone());

        let v = ctx.run(&BotActionArgs::SetGoal { goal: "  daily: the suite green  ".into() }).await.unwrap();
        assert_eq!((v["action"].as_str(), v["bot"].as_str(), v["by"].as_str()), (Some("set_goal"), Some("nightwatch"), Some("host")));
        assert_eq!(v["goal"], "daily: the suite green");
        assert!(v["line_error"].is_null(), "{v}");
        let line = v["recorded"].as_str().unwrap();
        assert!(line.starts_with("host had nightwatch set its goal: daily: the suite green, ") && ends_with_clock(line), "{line}");
        assert_eq!(f.store.bot_by_name("demo", "nightwatch").unwrap().unwrap().bot_goal.as_deref(), Some("daily: the suite green"));
        assert_eq!(lines(&f, &f.nightwatch).await, vec![line.to_owned()], "one line per action");
        assert_eq!(f.store.bot_by_name("demo", "watcher").unwrap().unwrap().bot_goal.as_deref(), Some("watch"));

        let v = ctx.run(&BotActionArgs::SetGoal { goal: "   ".into() }).await.unwrap();
        assert!(v["goal"].is_null());
        assert!(v["recorded"].as_str().unwrap().starts_with("host had nightwatch clear its goal, "));
        assert_eq!(f.store.bot_by_name("demo", "nightwatch").unwrap().unwrap().bot_goal, None);

        let v = ctx.run(&BotActionArgs::TakeTask { task: "261205-pErS".into() }).await.unwrap();
        assert_eq!((v["task"].as_str(), v["owner"].as_str(), v["lands_on"][0].as_str()), (Some("261205-pErS"), Some("nightwatch"), Some("main")), "the person's task became the bot's to decide; it still lands where it was opened");
        assert_eq!(v["line"], "nightwatch took this task");
        assert!(v["recorded"].as_str().unwrap().starts_with("host had nightwatch take 261205-pErS over, "), "{}", v["recorded"]);
        let t = f.store.task("261205-pErS").unwrap().unwrap();
        assert_eq!((t.owner.as_deref(), t.worktrees[0]["branch"].as_str()), (Some("nightwatch"), Some("main")));
        let owner_rows: Vec<_> = f.store.activities_of("261205-pErS").unwrap().into_iter().filter(|a| a.kind == "owner").collect();
        assert_eq!(owner_rows.len(), 1, "one owner row");
        assert_eq!(owner_rows[0].id, v["activity_id"].as_i64().unwrap());
        assert_eq!(owner_rows[0].result.as_ref().unwrap()["actor"], "host", "the person authorized it");
        assert_eq!(ctx.events.after(0).last().map(|e| e.change["state"].clone()), Some(json!("owner")));

        let v = ctx.run(&BotActionArgs::GiveTaskBack { task: "261205-pErS".into() }).await.unwrap();
        assert!(v["owner"].is_null());
        assert_eq!(v["lands_on"][0], "main");
        assert_eq!(v["line"], "you took this back from nightwatch");
        assert!(v["recorded"].as_str().unwrap().starts_with("host had nightwatch give 261205-pErS back, "), "{}", v["recorded"]);
        let t = f.store.task("261205-pErS").unwrap().unwrap();
        assert_eq!((t.owner.as_deref(), t.worktrees[0]["branch"].as_str()), (None, Some("main")));

        let v = ctx.run(&BotActionArgs::Land { title: "Record the Dock change".into(), description: "What: the Dock refresh.\nWhy: the release selects it.".into(), workflow: None }).await.unwrap();
        assert_eq!(v["task"]["id"], "261205-lanD");
        assert!(v["recorded"].as_str().unwrap().starts_with("host had nightwatch land 261205-lanD: Record the Dock change, "), "{}", v["recorded"]);
        assert_eq!(
            land.handed(),
            vec![crate::api::NewTask { jira: None,
                project: "demo".into(), title: "Record the Dock change".into(), desc: "What: the Dock refresh.\nWhy: the release selects it.".into(),
                spec_files: vec![], tags: vec![], model_overrides: Value::Null, workflow: Some("record".into()), repos: vec!["app".into()], created_by: "host".into(), owner: None,
            }]
        );

        let all = lines(&f, &f.nightwatch).await;
        assert_eq!(all.len(), 5, "{all:?}");
        assert!(all.iter().all(|l| l.starts_with("host had nightwatch ") && ends_with_clock(l)), "{all:?}");

        let blocked = f.d.join("not-a-directory");
        std::fs::write(&blocked, "a file where the data directory would go").unwrap();
        let mut broken = action_ctx(&f, &f.watcher, RoundStarter::Person, LandDouble::made());
        broken.data_dir = blocked;
        let v = broken.run(&BotActionArgs::SetGoal { goal: "one line".into() }).await.unwrap();
        assert_eq!(v["goal"], "one line");
        assert!(v["recorded"].is_null() && !v["line_error"].as_str().unwrap_or("").is_empty(), "{v}");
        assert_eq!(f.store.bot_by_name("demo", "watcher").unwrap().unwrap().bot_goal.as_deref(), Some("one line"), "the change itself is written");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_land_action_covers_every_declared_repository_so_a_hand_change_outside_the_home_is_found() {
        let f = bot_fixture("session-tools-land-repos");
        let ws = f.store.project_workspace("demo").unwrap();
        let g = |d: &std::path::Path, a: &[&str]| crate::project::git(d, a).unwrap();
        let knowledge = ws.join("knowledge");
        std::fs::create_dir_all(&knowledge).unwrap();
        g(&knowledge, &["init", "-q", "-b", "main"]);
        std::fs::write(knowledge.join("note.md"), "what the person wrote\n").unwrap();
        g(&knowledge, &["add", "-A"]);
        g(&knowledge, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        std::fs::write(
            ws.join("app/sandbar.project"),
            "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[[repositories]]\nid = \"knowledge\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[workflows.record]\ndefinition = \"builtin.land-only\"\n[roles.developer]\nagent = \"pi\"\nmodel = \"m\"\npermission = \"workspace-write\"\n",
        )
        .unwrap();
        g(&ws.join("app"), &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qam", "the project declares knowledge too"]);
        let land = LandDouble::made();
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Person, land.clone());
        let v = ctx.run(&BotActionArgs::Land { title: "Land the note".into(), description: "What: the note.\nWhy: the person wrote it.".into(), workflow: Some("record".into()) }).await.unwrap();
        assert!(v["task"]["id"].is_string(), "{v}");
        let handed = land.handed();
        assert_eq!(handed.len(), 1);
        assert_eq!(
            handed[0].repos,
            vec!["app".to_string(), "knowledge".to_string()],
            "the bot names no repository, so the task covers every declared one, home first and the rest in declaration order"
        );
        assert_eq!((handed[0].owner.as_deref(), handed[0].created_by.as_str(), handed[0].workflow.as_deref()), (None, "host", Some("record")));

        let prepared = crate::api::prepare_task(&f.store, handed[0].clone()).unwrap();
        assert!(prepared.land_only, "the workflow key the land action picked is the project's land-only one");
        let repos: Vec<&str> = prepared.row.worktrees.as_array().unwrap().iter().map(|w| w["repo"].as_str().unwrap()).collect();
        assert_eq!(repos, vec!["app", "knowledge"], "a land-only task opens no worktree and no branch: it lists the main checkouts it examines");

        std::fs::write(knowledge.join("note.md"), "what the person wrote, then edited\n").unwrap();
        let targets = prepared.input.repos.clone();
        assert_eq!(targets.iter().map(|r| canon(std::path::Path::new(&r.worktree))).collect::<Vec<_>>(), vec![canon(&ws.join("app")), canon(&knowledge)], "the land step examines each repository's main checkout");
        let says = |id: &str| {
            let r = targets.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("{id} is one of the task's repositories"));
            crate::activities::land_only::examine(std::path::Path::new(&r.worktree), &r.branch).unwrap()
        };
        assert!(matches!(says("app"), crate::activities::land_only::Examination::Skip { .. }), "the clean home checkout lands nothing");
        match says("knowledge") {
            crate::activities::land_only::Examination::Dirty { .. } => {}
            crate::activities::land_only::Examination::Skip { reason } => panic!("the hand change outside the home repository is skipped: {reason}"),
        }
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn the_boundary_table_refuses_by_name_and_a_refusal_writes_nothing() {
        let f = bot_fixture("session-tools-bot-refusals");
        let land = LandDouble::made();
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Person, land.clone());
        let refused = |r: ApiFault, status: axum::http::StatusCode, code: &str, says: &[&str]| {
            assert_eq!((r.status, r.code), (status, code), "{}", r.message);
            for s in says {
                assert!(r.message.contains(s), "{} does not say {s:?}", r.message);
            }
        };
        let forbidden = axum::http::StatusCode::FORBIDDEN;
        let conflict = axum::http::StatusCode::CONFLICT;

        refused(ctx.run(&BotActionArgs::TakeTask { task: "261205-othP".into() }).await.unwrap_err(), forbidden, "task-in-another-project", &["take_task refused", "261205-othP belongs to project \"other\"", "bot nightwatch is a bot of project \"demo\""]);
        refused(ctx.run(&BotActionArgs::GiveTaskBack { task: "261205-othP".into() }).await.unwrap_err(), forbidden, "task-in-another-project", &["give_task_back refused"]);
        refused(ctx.run(&BotActionArgs::TakeTask { task: "261205-cloS".into() }).await.unwrap_err(), conflict, "task-closed", &["261205-cloS is closed (completed)", "sandbar task reopen 261205-cloS"]);
        refused(ctx.run(&BotActionArgs::TakeTask { task: "261205-mErG".into() }).await.unwrap_err(), conflict, "merge-ticket-owner-is-its-branch", &["261205-mErG is a merge ticket"]);
        refused(ctx.run(&BotActionArgs::GiveTaskBack { task: "261205-mRgW".into() }).await.unwrap_err(), forbidden, "task-owned-by-another-bot", &["give_task_back refused: task 261205-mRgW is owned by bot watcher; bot nightwatch does not own it"]);
        refused(ctx.run(&BotActionArgs::GiveTaskBack { task: "261205-mRgP".into() }).await.unwrap_err(), forbidden, "task-owned-by-nobody", &["give_task_back refused: task 261205-mRgP is owned by nobody"]);
        refused(ctx.run(&BotActionArgs::TakeTask { task: "261205-othR".into() }).await.unwrap_err(), forbidden, "task-owned-by-another-bot", &["owned by bot watcher", "bot nightwatch never takes over another bot's task"]);
        refused(ctx.run(&BotActionArgs::GiveTaskBack { task: "261205-othR".into() }).await.unwrap_err(), forbidden, "task-owned-by-another-bot", &["owned by bot watcher", "nothing for it to give back"]);
        refused(ctx.run(&BotActionArgs::GiveTaskBack { task: "261205-pErS".into() }).await.unwrap_err(), forbidden, "task-owned-by-nobody", &["261205-pErS is owned by nobody", "nothing for it to give back"]);
        refused(ctx.run(&BotActionArgs::TakeTask { task: "261205-staT".into() }).await.unwrap_err(), forbidden, "bot-lands-on-its-branch", &["is land-only", "a standing land-only task is not handed to a bot", "bot/nightwatch"]);
        refused(ctx.run(&BotActionArgs::TakeTask { task: "261205-nOnE".into() }).await.unwrap_err(), axum::http::StatusCode::NOT_FOUND, "task-not-found", &["261205-nOnE"]);
        refused(BotActionArgs::parse(&json!({"action": "set_goal", "goal": "x", "bot": "watcher"})).unwrap_err(), axum::http::StatusCode::BAD_REQUEST, "bot-action-refused", &["`bot` does not belong to set_goal", "whose name is the session's and never a parameter"]);
        refused(ctx.run(&BotActionArgs::Land { title: "t".into(), description: "d".into(), workflow: Some("quickdev".into()) }).await.unwrap_err(), axum::http::StatusCode::BAD_REQUEST, "bot-action-refused", &["land refused", "\"quickdev\" is not this project's land-only workflow"]);
        let mut no_land = crate::project::load_workspace(&f.d.join("ws")).unwrap();
        no_land.project.workflows.retain(|_, w| w.definition != "builtin.land-only");
        assert_eq!(land_only_key(&no_land, None).unwrap_err().code, "no-land-only-workflow");
        let chat = action_ctx(&f, &f.person, RoundStarter::Person, LandDouble::made());
        refused(chat.run(&BotActionArgs::SetGoal { goal: "x".into() }).await.unwrap_err(), forbidden, "bot-action-not-a-bot", &["261205-p3rs is not a bot session"]);

        assert_eq!(f.store.bot_by_name("demo", "nightwatch").unwrap().unwrap().bot_goal.as_deref(), Some("watch"));
        assert_eq!(f.store.bot_by_name("demo", "watcher").unwrap().unwrap().bot_goal.as_deref(), Some("watch"));
        for (id, owner) in [("261205-pErS", None), ("261205-ownT", Some("nightwatch")), ("261205-othR", Some("watcher")), ("261205-mErG", Some("nightwatch")), ("261205-mrG2", Some("nightwatch")), ("261205-mrG3", Some("nightwatch")), ("261205-mRgW", Some("watcher")), ("261205-mRgP", None), ("261205-staT", None), ("261205-othP", None)] {
            assert_eq!(f.store.task(id).unwrap().unwrap().owner.as_deref(), owner, "{id}");
            assert!(f.store.activities_of(id).unwrap().is_empty(), "{id}");
        }
        assert!(lines(&f, &f.nightwatch).await.is_empty());
        assert!(lines(&f, &f.person).await.is_empty());
        assert!(land.handed().is_empty(), "nothing reached the creation");

        let v = ctx.run(&BotActionArgs::TakeTask { task: "261205-ownT".into() }).await.unwrap();
        assert_eq!(v["changed"], false);
        assert!(v["note"].as_str().unwrap().contains("already nightwatch's"), "{v}");
        assert!(f.store.activities_of("261205-ownT").unwrap().is_empty());
        assert!(lines(&f, &f.nightwatch).await.is_empty());
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn a_rounds_source_is_what_decides_who_started_it() {
        assert_eq!(RoundStarter::of_source(None), RoundStarter::Person);
        assert_eq!(RoundStarter::of_source(Some(&json!({"kind": "person"}))), RoundStarter::Person);
        assert_eq!(RoundStarter::of_source(Some(&json!({"kind": "time", "subscription": "s", "condition": "interval"}))), RoundStarter::Itself);
        assert_eq!(RoundStarter::of_source(Some(&json!({"kind": "task", "subscription": "s", "condition": "landed"}))), RoundStarter::Itself);
        assert_eq!(RoundStarter::of_source(None).relay("set_goal", "nightwatch").unwrap(), "host");
        assert!(RoundStarter::of_source(Some(&json!({"kind": "task"}))).relay("set_goal", "nightwatch").unwrap_err().message.contains(RoundStarter::NOT_STARTED_BY_A_PERSON));
    }

    #[tokio::test]
    async fn a_round_the_bot_woke_itself_may_not_relay_a_persons_word() {
        let f = bot_fixture("session-tools-bot-woken");
        let land = LandDouble::made();
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, land.clone());
        for args in [
            BotActionArgs::SetGoal { goal: "mine now".into() },
            BotActionArgs::TakeTask { task: "261205-pErS".into() },
            BotActionArgs::GiveTaskBack { task: "261205-ownT".into() },
            BotActionArgs::Land { title: "t".into(), description: "d".into(), workflow: None },
        ] {
            let r = ctx.run(&args).await.unwrap_err();
            assert_eq!((r.status, r.code), (axum::http::StatusCode::FORBIDDEN, "bot-action-needs-a-person"), "{}", r.message);
            assert!(r.message.starts_with(&format!("{} refused for bot nightwatch: {}", args.action(), RoundStarter::NOT_STARTED_BY_A_PERSON)), "{}", r.message);
            assert!(r.message.contains("only in a round a person's message started") && r.message.contains("attribution, not authentication"), "{}", r.message);
        }
        assert_eq!(RoundStarter::Person.relay("set_goal", "nightwatch").unwrap(), "host", "a person's round relays the person's authority");
        assert_eq!(f.store.bot_by_name("demo", "nightwatch").unwrap().unwrap().bot_goal.as_deref(), Some("watch"));
        assert_eq!(f.store.task("261205-pErS").unwrap().unwrap().owner, None);
        assert_eq!(f.store.task("261205-ownT").unwrap().unwrap().owner.as_deref(), Some("nightwatch"));
        assert!(f.store.activities_of("261205-pErS").unwrap().is_empty() && f.store.activities_of("261205-ownT").unwrap().is_empty());
        assert!(lines(&f, &f.nightwatch).await.is_empty());
        assert!(land.handed().is_empty());
        let tools = bot_action_tools(action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made()));
        let e = call_async(&tools[0], json!({"action": "set_goal", "goal": "mine now"})).await.unwrap_err().to_string();
        assert!(e.contains("bot-action-needs-a-person: set_goal refused for bot nightwatch: this round was not started by a person; ask one"), "{e}");
        let e = crate::subscriptions::set_goal(&f.store, &f.nightwatch, "mine", "nightwatch").unwrap_err();
        assert!(e.contains("nightwatch cannot change its own goal"), "{e}");

        let signing = SigningDouble::made();
        let mut own = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        own.signing = signing.clone();
        let v = own.run(&BotActionArgs::Approve { task: "261205-clnT".into() }).await.unwrap();
        assert_eq!((v["signed_by"].as_str(), v["by"].as_str()), (Some("nightwatch"), Some("nightwatch")), "its own authority, nobody relayed: {v}");
        assert_eq!(signing.signed(), vec![("261205-clnT".to_owned(), "nightwatch".to_owned())]);
        let v = own.run(&BotActionArgs::HandOver { task: "261205-blkT".into(), reason: "a design decision".into() }).await.unwrap();
        assert_eq!((v["owner"].as_str(), v["by"].as_str()), (None, Some("nightwatch")), "{}", v);
        let all = lines(&f, &f.nightwatch).await;
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all[0].starts_with("nightwatch signed 261205-clnT, ") && all[1].starts_with("nightwatch gave 261205-blkT back to a person: a design decision, "), "{all:?}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_wrong_shape_is_refused_with_the_action_named_before_anything_is_done() {
        let f = bot_fixture("session-tools-bot-shape");
        let tools = bot_action_tools(action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made()));
        let t = &tools[0];
        let cases: [(Value, &str); 14] = [
            (json!({"action": "set_goal"}), "bot-action-refused: set_goal needs `goal`: the one-line goal; an empty string clears it"),
            (json!({"action": "set_goal", "task": "261205-pErS"}), "`task` does not belong to set_goal; `task` is for take_task and give_task_back and approve and hand_over and cancel and continue and resolve_rebase and front; set_goal changes this bot's own goal"),
            (json!({"action": "land", "goal": "x"}), "`goal` does not belong to land; `goal` is for set_goal"),
            (json!({"action": "explode"}), "unknown action \"explode\"; the actions are set_goal, take_task, give_task_back, land, approve, hand_over, cancel, continue, resolve_rebase"),
            (json!({"action": "land", "title": "t"}), "land needs `description`: what the diff does, written from it"),
            (json!({"action": "take_task", "task": 42}), "`task` of take_task must be a string: the id of the open task the person hands over"),
            (json!({"action": "give_task_back"}), "give_task_back needs `task`: the id of the task the person takes back"),
            (json!("land it"), "the arguments must be an object with an `action`"),
            (json!({"action": "hand_over", "task": "261205-blkT"}), "hand_over needs `reason`: one line of why the task is a person's now"),
            (json!({"action": "approve", "task": "261205-clnT", "reason": "x"}), "`reason` does not belong to approve; `reason` is for hand_over"),
            (json!({"action": "hand_over", "task": "261205-blkT", "reason": "   "}), "hand_over needs `reason`: one line of why, not an empty one"),
            (json!({"action": "continue"}), "continue needs `task`: the id of this bot's own task whose stopped round continues"),
            (json!({"action": "continue", "task": "261205-stpT", "reason": "x"}), "`reason` does not belong to continue; `reason` is for hand_over"),
            (json!({"action": "resolve_rebase", "task": "  "}), "resolve_rebase needs `task`: the id of the task, not an empty one"),
        ];
        for (args, said) in cases {
            let e = t.prepare_arguments(args.clone()).unwrap_err().to_string();
            assert!(e.contains(said), "{args}: {e}");
            let e = call_async(t, args.clone()).await.unwrap_err().to_string();
            assert!(e.contains(said), "{args}: {e}");
        }
        let e = t.prepare_arguments(json!({"action": "take_task", "task": "  "})).unwrap_err().to_string();
        assert!(e.contains("take_task needs `task`: the id of the task, not an empty one"), "{e}");
        let good = json!({"action": "give_task_back", "task": "261205-ownT"});
        assert_eq!(t.prepare_arguments(good.clone()).unwrap(), good);
        assert_eq!(BotActionArgs::parse(&json!({"action": "land", "title": "t", "description": "d", "workflow": "  "})).unwrap(), BotActionArgs::Land { title: "t".into(), description: "d".into(), workflow: None });
        assert_eq!(BotActionArgs::parse(&json!({"action": "hand_over", "task": " 261205-blkT ", "reason": "  a design decision "})).unwrap(), BotActionArgs::HandOver { task: "261205-blkT".into(), reason: "a design decision".into() }, "the id and the why are trimmed");
        assert_eq!(f.store.task("261205-ownT").unwrap().unwrap().owner.as_deref(), Some("nightwatch"));
        assert!(f.store.activities_of("261205-ownT").unwrap().is_empty());
        assert!(lines(&f, &f.nightwatch).await.is_empty());
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_action_goal_change_and_the_goal_route_leave_the_same_record() {
        let f = bot_fixture("session-tools-bot-same-record");
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made());
        ctx.run(&BotActionArgs::SetGoal { goal: "  daily: the suite green  ".into() }).await.unwrap();
        let events = crate::events::EventLog::new();
        let v = crate::api::change_goal(&f.store, &f.data_dir, &events, "watcher", Some("demo"), "  daily: the suite green  ", "host").await.ok().expect("the person's route sets it");
        assert_eq!(v["goal"], "daily: the suite green");
        let (n, w) = (f.store.bot_by_name("demo", "nightwatch").unwrap().unwrap(), f.store.bot_by_name("demo", "watcher").unwrap().unwrap());
        assert_eq!(n.bot_goal, w.bot_goal, "the same record on the bot");
        assert_eq!(n.bot_goal.as_deref(), Some("daily: the suite green"));
        let (ln, lw) = (lines(&f, &n).await, lines(&f, &w).await);
        assert_eq!((ln.len(), lw.len()), (1, 1));
        assert_eq!(lw[0], "goal set by host: daily: the suite green", "the route's line");
        assert!(ln[0].starts_with("host had nightwatch set its goal: daily: the suite green, ") && ends_with_clock(&ln[0]), "{}", ln[0]);
        ctx.run(&BotActionArgs::SetGoal { goal: "".into() }).await.unwrap();
        crate::api::change_goal(&f.store, &f.data_dir, &events, "watcher", Some("demo"), "", "host").await.ok().unwrap();
        assert_eq!(f.store.bot_by_name("demo", "nightwatch").unwrap().unwrap().bot_goal, f.store.bot_by_name("demo", "watcher").unwrap().unwrap().bot_goal);
        assert_eq!(lines(&f, &f.store.bot_by_name("demo", "watcher").unwrap().unwrap()).await.len(), 2);

        let v = ctx.run(&BotActionArgs::TakeTask { task: "261205-pErS".into() }).await.unwrap();
        let loaded = crate::project::load_workspace(&f.d.join("ws")).unwrap();
        let change = crate::api::owner_change_plan(&f.store, &loaded, "261205-pEr2", "host", Some("nightwatch".into())).unwrap().expect("the person hands it over");
        let person_act = crate::api::apply_owner_change(&f.store, &change).unwrap();
        let row = |id: &str, act: i64| f.store.activities_of(id).unwrap().into_iter().find(|a| a.id == act).expect("the owner row");
        let (a, b) = (row("261205-pErS", v["activity_id"].as_i64().unwrap()), row("261205-pEr2", person_act));
        assert_eq!((a.kind.as_str(), a.status.clone(), a.reason.clone(), a.result.clone()), (b.kind.as_str(), b.status.clone(), b.reason.clone(), b.result.clone()), "the same activity row");
        assert_eq!(a.result.as_ref().unwrap()["actor"], "host");
        assert_eq!(f.store.task("261205-pErS").unwrap().unwrap().owner, f.store.task("261205-pEr2").unwrap().unwrap().owner);
        assert_eq!(f.store.task("261205-pErS").unwrap().unwrap().worktrees[0]["branch"], f.store.task("261205-pEr2").unwrap().unwrap().worktrees[0]["branch"]);
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn land_relays_a_creation_refusal_in_words_and_records_nothing() {
        let f = bot_fixture("session-tools-bot-land-refused");
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::refusing());
        let r = ctx.run(&BotActionArgs::Land { title: "Record it".into(), description: "what and why".into(), workflow: None }).await.unwrap_err();
        assert_eq!((r.status, r.code), (axum::http::StatusCode::BAD_REQUEST, "project-refused"));
        assert!(r.message.contains("project \"demo\" could not be opened"), "{}", r.message);
        assert!(lines(&f, &f.nightwatch).await.is_empty(), "a refusal records nothing");
        let tools = bot_action_tools(action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::refusing()));
        let e = call_async(&tools[0], json!({"action": "land", "title": "Record it", "description": "what and why"})).await.unwrap_err().to_string();
        assert!(e.contains("project-refused: project \"demo\" could not be opened"), "{e}");
        assert!(lines(&f, &f.nightwatch).await.is_empty());

        let mut loaded = crate::project::load_workspace(&f.d.join("ws")).unwrap();
        assert_eq!(land_only_key(&loaded, None).unwrap(), "record", "the project's one land-only key");
        assert_eq!(land_only_key(&loaded, Some("record")).unwrap(), "record");
        assert_eq!(land_only_key(&loaded, Some("  ")).unwrap(), "record", "a blank is no key");
        assert_eq!(land_only_key(&loaded, Some(" record ")).unwrap(), "record", "a key is trimmed");
        loaded.project.workflows.remove("record");
        let r = land_only_key(&loaded, None).unwrap_err();
        assert_eq!((r.status, r.code), (axum::http::StatusCode::CONFLICT, "no-land-only-workflow"));
        assert!(r.message.contains("project \"demo\" declares no land-only workflow"), "{}", r.message);
        let mut second = loaded.project.workflows["quickdev"].clone();
        second.definition = "builtin.land-only".into();
        loaded.project.workflows.insert("b".into(), second.clone());
        loaded.project.workflows.insert("a".into(), second);
        let r = land_only_key(&loaded, None).unwrap_err();
        assert_eq!(r.code, "bot-action-refused");
        assert!(r.message.contains("declares several land-only workflows (a, b); name one in `workflow`"), "{}", r.message);
        assert_eq!(land_only_key(&loaded, Some("b")).unwrap(), "b");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_signs_its_own_waiting_task_by_ownership_in_any_round_through_the_persons_gate() {
        let f = bot_fixture("session-tools-bot-approve");
        let signing = SigningDouble::made();
        let mut woken = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        woken.signing = signing.clone();
        let v = woken.run(&BotActionArgs::Approve { task: "261205-clnT".into() }).await.unwrap();
        assert_eq!((v["action"].as_str(), v["task"].as_str(), v["signed_by"].as_str(), v["by"].as_str()), (Some("approve"), Some("261205-clnT"), Some("nightwatch"), Some("nightwatch")), "{v}");
        assert_eq!(v["view"]["approval"]["actor"], "nightwatch", "the gate's answer carries the bot as the actor");
        assert!(v["line_error"].is_null(), "{v}");
        let line = v["recorded"].as_str().unwrap();
        assert!(line.starts_with("nightwatch signed 261205-clnT, ") && ends_with_clock(line), "{line}");
        assert_eq!(signing.signed(), vec![("261205-clnT".to_owned(), "nightwatch".to_owned())], "the person's gate, handed the bot as its actor");

        let mut persons = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made());
        persons.signing = signing.clone();
        let v = persons.run(&BotActionArgs::Approve { task: "261205-clnT".into() }).await.unwrap();
        assert_eq!(v["by"], "nightwatch", "the bot's own authority, never the person's");
        assert_eq!(signing.signed().len(), 2);

        let mut tools_ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        tools_ctx.signing = signing.clone();
        let tools = bot_action_tools(tools_ctx);
        let ok = call_async(&tools[0], json!({"action": "approve", "task": "261205-clnT"})).await.unwrap();
        assert_eq!(ok.details["signed_by"], "nightwatch");

        let all = lines(&f, &f.nightwatch).await;
        assert_eq!(all.len(), 3, "{all:?}");
        assert!(all.iter().all(|l| l.starts_with("nightwatch signed 261205-clnT, ") && ends_with_clock(l)), "{all:?}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn approve_is_refused_where_the_conditions_do_not_hold_and_nothing_is_written() {
        let f = bot_fixture("session-tools-bot-approve-refusals");
        let signing = SigningDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.signing = signing.clone();
        let forbidden = axum::http::StatusCode::FORBIDDEN;
        let conflict = axum::http::StatusCode::CONFLICT;
        let approve = |task: &str| BotActionArgs::Approve { task: task.into() };

        refused_fault(ctx.run(&approve("261205-othP")).await.unwrap_err(), forbidden, "task-in-another-project", &["approve refused", "bot nightwatch is a bot of project \"demo\""]);
        refused_fault(ctx.run(&approve("261205-pErS")).await.unwrap_err(), forbidden, "task-owned-by-nobody", &["261205-pErS is owned by nobody; nightwatch may not approve it"]);
        refused_fault(ctx.run(&approve("261205-othR")).await.unwrap_err(), forbidden, "task-owned-by-another-bot", &["owned by bot watcher; nightwatch may not approve it"]);
        refused_fault(ctx.run(&approve("261205-mErG")).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["a merge ticket is approved by a person, not a bot; bot nightwatch may not approve task 261205-mErG", "what a bot has on the merge ticket it keeps is `continue`"]);
        for id in ["261205-mRgW", "261205-mRgP"] {
            let said = format!("a merge ticket is approved by a person, not a bot; bot nightwatch may not approve task {id}");
            refused_fault(ctx.run(&approve(id)).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &[&said, crate::api::WHAT_A_BOT_HAS_ON_ITS_MERGE_TICKET]);
        }
        refused_fault(ctx.run(&approve("261205-cloB")).await.unwrap_err(), conflict, "task-closed", &["261205-cloB is already closed (canceled)"]);
        refused_fault(ctx.run(&approve("261205-ownT")).await.unwrap_err(), conflict, "task-not-waiting-for-approval", &["cannot approve task 261205-ownT: the task is not waiting", "The control plane signs a bot's task at its gate by itself"]);
        refused_fault(ctx.run(&approve("261205-blkT")).await.unwrap_err(), conflict, "review-still-blocking", &[crate::api::REVIEW_STILL_BLOCKING]);
        refused_fault(ctx.run(&approve("261205-redT")).await.unwrap_err(), conflict, "verification-still-red", &["tests:app (red)", crate::api::CHECKS_STILL_RED]);
        refused_fault(ctx.run(&approve("261205-lndT")).await.unwrap_err(), conflict, "verification-still-red", &["tests:app (red)", crate::api::CHECKS_STILL_RED, "continue it (bot_action continue)"]);
        refused_fault(ctx.run(&approve("261205-rndT")).await.unwrap_err(), conflict, "verification-still-red", &["tests:app (red)", crate::api::CHECKS_STILL_RED, "continue it (bot_action continue)"]);
        refused_fault(ctx.run(&approve("261205-agnT")).await.unwrap_err(), conflict, "verification-still-red", &["tests:app (error)", crate::api::CHECKS_STILL_RED, "continue it (bot_action continue)"]);
        assert!(!crate::api::CHECKS_STILL_RED.contains("hand_over"), "{}", crate::api::CHECKS_STILL_RED);
        refused_fault(ctx.run(&approve("261205-stpT")).await.unwrap_err(), conflict, "task-not-reviewed", &[crate::api::NOT_REVIEWED]);
        assert!(signing.signed().is_empty(), "nothing reached the gate: {:?}", signing.signed());
        assert!(lines(&f, &f.nightwatch).await.is_empty(), "a refusal records nothing");

        let mut persons = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made());
        persons.signing = signing.clone();
        refused_fault(persons.run(&approve("261205-pErS")).await.unwrap_err(), forbidden, "task-owned-by-nobody", &["owned by nobody"]);
        refused_fault(persons.run(&approve("261205-mErG")).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["not a bot"]);
        let chat = action_ctx(&f, &f.person, RoundStarter::Person, LandDouble::made());
        refused_fault(chat.run(&approve("261205-pErS")).await.unwrap_err(), forbidden, "bot-action-not-a-bot", &["261205-p3rs is not a bot session"]);
        assert!(signing.signed().is_empty());

        for (id, owner) in [("261205-clnT", Some("nightwatch")), ("261205-blkT", Some("nightwatch")), ("261205-redT", Some("nightwatch")), ("261205-stpT", Some("nightwatch")), ("261205-pErS", None), ("261205-mErG", Some("nightwatch")), ("261205-mRgW", Some("watcher")), ("261205-mRgP", None)] {
            assert_eq!(f.store.task(id).unwrap().unwrap().owner.as_deref(), owner, "{id}");
        }
        for (id, n) in [("261205-clnT", 4), ("261205-blkT", 4), ("261205-redT", 3), ("261205-stpT", 2), ("261205-lndT", 7), ("261205-rndT", 13), ("261205-agnT", 15)] {
            assert_eq!(f.store.activities_of(id).unwrap().len(), n, "{id}: no row was added");
            assert_eq!(crate::api::waiting_for(&f.store.activities_of(id).unwrap(), None).is_some(), true, "{id}: the wait stands");
        }
        assert!(ctx.events.after(0).is_empty(), "a refusal feeds no event");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn hand_over_moves_the_owner_to_a_person_and_the_waiting_row_carries_the_bots_reason() {
        let f = bot_fixture("session-tools-bot-hand-over");
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        let why = "the schema change is a design decision";
        let v = ctx.run(&BotActionArgs::HandOver { task: "261205-blkT".into(), reason: format!("  {why}  ") }).await.unwrap();
        assert_eq!((v["action"].as_str(), v["task"].as_str(), v["by"].as_str(), v["why"].as_str()), (Some("hand_over"), Some("261205-blkT"), Some("nightwatch"), Some(why)), "{v}");
        assert!(v["owner"].is_null(), "a person's task has no owner");
        assert_eq!(v["lands_on"][0], "bot/nightwatch", "the bot's task keeps landing on its own branch after the hand-back");
        assert_eq!(v["line"], format!("nightwatch gave this task back: {why}"));
        assert!(v["line_error"].is_null(), "{v}");
        let t = f.store.task("261205-blkT").unwrap().unwrap();
        assert_eq!((t.owner.clone(), t.worktrees[0]["branch"].as_str()), (None, Some("bot/nightwatch")));
        let acts = f.store.activities_of("261205-blkT").unwrap();
        let owner_rows: Vec<_> = acts.iter().filter(|a| a.kind == "owner").collect();
        assert_eq!(owner_rows.len(), 1, "one owner row, the bot's own act");
        assert_eq!(owner_rows[0].id, v["activity_id"].as_i64().unwrap());
        assert_eq!(owner_rows[0].reason.as_deref(), Some(format!("nightwatch gave this task back: {why}").as_str()), "the step shows the sentence");
        let recorded = owner_rows[0].result.clone().unwrap();
        assert_eq!((recorded["actor"].as_str(), recorded["from"].as_str(), recorded["why"].as_str()), (Some("nightwatch"), Some("nightwatch"), Some(why)));
        assert!(recorded["to"].is_null(), "{recorded}");
        let events = ctx.events.after(0);
        let event = events.last().expect("the owner event");
        assert_eq!((event.change["state"].as_str(), event.change["owner"].clone(), event.change["actor"].as_str(), event.change["reason"].as_str()), (Some("owner"), Value::Null, Some("nightwatch"), Some(why)));

        let all = lines(&f, &f.nightwatch).await;
        assert_eq!(all.len(), 1, "{all:?}");
        assert!(all[0].starts_with(&format!("nightwatch gave 261205-blkT back to a person: {why}, ")) && ends_with_clock(&all[0]), "{}", all[0]);

        assert_eq!(crate::api::waiting_for(&acts, None), Some(crate::types::WaitKind::Rework));
        let reason = crate::api::task_reason(&acts).expect("the task waits");
        assert!(reason.starts_with(&format!("nightwatch gave this task back: {why}\n")), "{reason}");
        assert!(reason.contains("finding 0"), "the review's finding is still said: {reason}");

        let persons = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made());
        let v = persons.run(&BotActionArgs::HandOver { task: "261205-redT".into(), reason: "the check needs a host".into() }).await.unwrap();
        assert_eq!((v["owner"].as_str(), v["by"].as_str()), (None, Some("nightwatch")), "{}", v);
        assert_eq!(f.store.task("261205-redT").unwrap().unwrap().owner, None);
        assert_eq!(lines(&f, &f.nightwatch).await.len(), 2);

        let tools = bot_action_tools(action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made()));
        let ok = call_async(&tools[0], json!({"action": "hand_over", "task": "261205-stpT", "reason": "the round needs a person"})).await.unwrap();
        assert_eq!((ok.details["owner"].as_str(), ok.details["why"].as_str()), (None, Some("the round needs a person")));
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn hand_over_is_refused_by_name_and_writes_nothing() {
        let f = bot_fixture("session-tools-bot-hand-over-refusals");
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        let forbidden = axum::http::StatusCode::FORBIDDEN;
        let conflict = axum::http::StatusCode::CONFLICT;
        let hand = |task: &str| BotActionArgs::HandOver { task: task.into(), reason: "why".into() };
        refused_fault(ctx.run(&hand("261205-othP")).await.unwrap_err(), forbidden, "task-in-another-project", &["hand_over refused"]);
        refused_fault(ctx.run(&hand("261205-pErS")).await.unwrap_err(), forbidden, "task-owned-by-nobody", &["261205-pErS is owned by nobody; nightwatch may not hand_over it"]);
        refused_fault(ctx.run(&hand("261205-othR")).await.unwrap_err(), forbidden, "task-owned-by-another-bot", &["owned by bot watcher; nightwatch may not hand_over it"]);
        refused_fault(ctx.run(&hand("261205-mRgW")).await.unwrap_err(), forbidden, "merge-ticket-owned-by-another-bot", &["merge ticket 261205-mRgW is owned by bot watcher; bot nightwatch may not hand_over it"]);
        refused_fault(ctx.run(&hand("261205-mRgP")).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["merge ticket 261205-mRgP is a person's now, not bot nightwatch's to keep; bot nightwatch may not hand_over it"]);
        refused_fault(ctx.run(&hand("261205-cloB")).await.unwrap_err(), conflict, "task-closed", &["261205-cloB is closed (canceled)"]);
        refused_fault(ctx.run(&BotActionArgs::HandOver { task: "261205-blkT".into(), reason: "   ".into() }).await.unwrap_err(), axum::http::StatusCode::BAD_REQUEST, "task-refused", &["hand_over needs a line of why"]);
        refused_fault(ctx.run(&BotActionArgs::HandOver { task: "261205-nOnE".into(), reason: "why".into() }).await.unwrap_err(), axum::http::StatusCode::NOT_FOUND, "task-not-found", &["261205-nOnE"]);
        assert!(lines(&f, &f.nightwatch).await.is_empty(), "a refusal records nothing");
        assert!(ctx.events.after(0).is_empty(), "a refusal feeds no event");
        for (id, owner) in [("261205-clnT", Some("nightwatch")), ("261205-blkT", Some("nightwatch")), ("261205-redT", Some("nightwatch")), ("261205-stpT", Some("nightwatch")), ("261205-othR", Some("watcher")), ("261205-pErS", None), ("261205-mErG", Some("nightwatch")), ("261205-mrG2", Some("nightwatch")), ("261205-mrG3", Some("nightwatch")), ("261205-mRgW", Some("watcher")), ("261205-mRgP", None), ("261205-cloB", Some("nightwatch"))] {
            let t = f.store.task(id).unwrap().unwrap();
            assert_eq!(t.owner.as_deref(), owner, "{id}");
            assert!(f.store.activities_of(id).unwrap().iter().all(|a| a.kind != "owner"), "{id}: no owner row");
        }
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_human_owned_task_is_unchanged() {
        let f = bot_fixture("session-tools-bot-human");
        let signing = SigningDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.signing = signing.clone();
        for args in [BotActionArgs::Approve { task: "261205-pErS".into() }, BotActionArgs::HandOver { task: "261205-pErS".into(), reason: "mine".into() }] {
            let r = ctx.run(&args).await.unwrap_err();
            assert_eq!((r.status, r.code), (axum::http::StatusCode::FORBIDDEN, "task-owned-by-nobody"), "{}: {}", args.action(), r.message);
        }
        let person = f.store.task("261205-pErS").unwrap().unwrap();
        assert_eq!((person.owner.clone(), person.worktrees[0]["branch"].as_str()), (None, Some("main")));
        assert!(f.store.activities_of("261205-pErS").unwrap().is_empty());
        assert!(signing.signed().is_empty() && lines(&f, &f.nightwatch).await.is_empty());
        assert_eq!(crate::activities::signing_owner(&person), None, "the control plane signs nobody for a person's task");
        assert_eq!(crate::activities::signing_owner(&f.store.task("261205-clnT").unwrap().unwrap()), Some("nightwatch"));
        assert_eq!(crate::activities::signing_owner(&f.store.task("261205-mErG").unwrap().unwrap()), None, "a merge ticket is a person's to approve, whoever owns it");
        assert_eq!(crate::activities::signing_owner(&f.store.task("261205-cloB").unwrap().unwrap()), None, "a closed task signs nothing");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_signs_a_main_landing_task_it_was_handed() {
        let f = bot_fixture("session-tools-bot-main-landing");
        let signing = SigningDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made());
        ctx.signing = signing.clone();
        let v = ctx.run(&BotActionArgs::TakeTask { task: "261205-pErS".into() }).await.unwrap();
        assert_eq!(v["owner"], "nightwatch", "{v}");
        let t = f.store.task("261205-pErS").unwrap().unwrap();
        assert_eq!((t.owner.as_deref(), t.worktrees[0]["branch"].as_str()), (Some("nightwatch"), Some("main")), "the hand-over moves who decides, not where it lands");
        assert_eq!(crate::activities::signing_owner(&t), Some("nightwatch"));

        let mut own = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        own.signing = signing.clone();
        let refused = own.run(&BotActionArgs::Approve { task: "261205-pErS".into() }).await.unwrap_err();
        assert_eq!((refused.status, refused.code), (axum::http::StatusCode::CONFLICT, "task-not-waiting-for-approval"), "ownership and the branch let the approve through to the ordinary wait check: {}", refused.message);
        assert!(!refused.message.contains("landing-needs-a-person"), "{}", refused.message);
        assert_eq!(crate::api::bot_sign_refusal(&f.store, "261205-pErS", "watcher").unwrap_err().code, "task-owned-by-another-bot", "another bot is still refused, by ownership");

        let wait = f.store.start_activity("261205-pErS", "approval", Some(1)).unwrap();
        let v = own.run(&BotActionArgs::Approve { task: "261205-pErS".into() }).await.unwrap();
        assert_eq!((v["signed_by"].as_str(), v["by"].as_str()), (Some("nightwatch"), Some("nightwatch")), "{v}");
        assert_eq!(signing.signed(), vec![("261205-pErS".to_owned(), "nightwatch".to_owned())], "the person's gate, handed the bot as its actor, for a landing on main");
        let t = f.store.task("261205-pErS").unwrap().unwrap();
        assert_eq!(t.worktrees[0]["branch"], "main", "the signature moves nothing: the task still lands where the person opened it");
        assert!(wait > 0);
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn a_bot_never_opens_a_main_landing_task_and_a_person_always_does() {
        let f = bot_fixture("session-tools-task-identity");
        let opened = |session: &str| {
            let s = f.store.session(session).unwrap().unwrap();
            let (created_by, owner) = crate::api::session_task_identity(&s);
            let prepared = crate::api::prepare_task(&f.store, crate::api::NewTask { jira: None,
                project: "demo".into(), title: "t".into(), desc: "d".into(), spec_files: vec![], tags: vec![],
                model_overrides: Value::Null, workflow: Some("quickdev".into()), repos: vec![], created_by: created_by.clone(), owner: owner.clone(),
            }).unwrap();
            let branch = prepared.row.worktrees[0]["branch"].as_str().unwrap().to_owned();
            (created_by, owner, branch)
        };
        assert_eq!(opened("261205-nGhT"), ("nightwatch".to_owned(), Some("nightwatch".to_owned()), "bot/nightwatch".to_owned()), "a bot's open_task owns its task from the start, and the task lands on the bot's branch");
        assert_eq!(opened("261205-p3rs"), ("session:261205-p3rs".to_owned(), None, "main".to_owned()), "a person's session opens a person's task, and it lands on the project's branch");
        let _ = std::fs::remove_dir_all(&f.d);
    }
