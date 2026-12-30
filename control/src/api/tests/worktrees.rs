    use super::*;

    #[test]
    fn a_twelve_repository_project_opens_exactly_one_worktree_and_one_branch() {
        let (_ws, store) = twelve_repository_workspace("api-home-only");
        let p = prepare_task(&store, new_task(Vec::new())).unwrap();
        let worktrees = p.row.worktrees.as_array().unwrap();
        assert_eq!(worktrees.len(), 1);
        assert_eq!(worktrees[0]["repo"], "a", "the home is the first declared repository");
        assert_eq!(worktrees[0]["branch"], "main");
        assert_eq!(p.input.repos.len(), 1);
        assert!(Path::new(p.input.repos[0].worktree.as_str()).join(".git").exists());
    }

    #[test]
    fn a_ticket_predeclares_repositories_in_declaration_order_and_refuses_an_unknown_id_by_name() {
        let (_ws, store) = twelve_repository_workspace("api-predeclared");
        let p = prepare_task(&store, new_task(vec!["c".into(), "b".into()])).unwrap();
        let ids: Vec<&str> = p.input.repos.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"], "the home plus the pre-declared ids, in declaration order");
        let worktrees: Vec<&str> = p.row.worktrees.as_array().unwrap().iter().map(|w| w["repo"].as_str().unwrap()).collect();
        assert_eq!(worktrees, vec!["a", "b", "c"]);

        let e = prepare_task(&store, new_task(vec!["b".into(), "zzz".into()])).err().unwrap();
        assert_eq!(e.code, "repo-not-in-project");
        for id in ["a", "b", "c", "knowledge", "zzz"] {
            assert!(e.message.contains(id), "the refusal names {id}: {}", e.message);
        }
    }

    #[test]
    fn repo_open_adds_one_worktree_records_it_and_a_second_call_is_a_no_op() {
        let (_ws, store) = twelve_repository_workspace("api-repo-open");
        let p = prepare_task(&store, new_task(Vec::new())).unwrap();
        let first = crate::repo_open::open_repo(&store, &p.row.id, "c").unwrap();
        assert_eq!(first["opened"], true);
        assert_eq!(first["repo"], "c");
        assert!(Path::new(first["worktree"].as_str().unwrap()).join(".git").exists());
        let after = store.task(&p.row.id).unwrap().unwrap();
        assert_eq!(after.worktrees.as_array().unwrap().len(), 2);
        assert_eq!(after.worktrees[1]["repo"], "c");
        assert!(after.worktrees[1]["base_commit"].as_str().is_some_and(|b| !b.is_empty()));

        let again = crate::repo_open::open_repo(&store, &p.row.id, "c").unwrap();
        assert_eq!(again["opened"], false);
        assert_eq!(again["worktree"], first["worktree"]);
        assert_eq!(store.task(&p.row.id).unwrap().unwrap().worktrees.as_array().unwrap().len(), 2, "a second call changes nothing");

        let e = crate::repo_open::open_repo(&store, &p.row.id, "zzz").unwrap_err();
        assert_eq!(e.code, "repo-not-in-project");
        assert!(e.message.contains("knowledge") && e.message.contains("zzz"), "{}", e.message);
    }

    #[test]
    fn a_repository_first_used_in_a_later_round_stands_on_the_base_the_task_opened_at() {
        let (ws, store) = twelve_repository_workspace("api-repo-open-one-base");
        let g = |repo: &str, args: &[&str]| crate::project::git(&ws.join(repo), args).unwrap();
        let main_tip = |repo: &str| g(repo, &["rev-parse", "refs/heads/main"]);
        let a_opened = main_tip("a");
        let c_opened = main_tip("c");
        let p = prepare_task(&store, new_task(Vec::new())).unwrap();
        let t = store.task(&p.row.id).unwrap().unwrap();
        let ids: Vec<&str> = t.bases.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(ids, vec!["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "knowledge"], "every repository the project declares has a recorded base, with or without a worktree");
        assert_eq!(t.bases["a"], json!({"branch": "main", "base_commit": a_opened}), "the recorded base of the home is the base its worktree was made at");
        assert_eq!(p.row.worktrees[0]["base_commit"], a_opened.as_str(), "and the row's worktree entry agrees with it");
        assert_eq!(t.bases["c"]["base_commit"], c_opened.as_str(), "the repository without a worktree has the same moment's base");

        for id in ["c", "knowledge"] {
            std::fs::write(ws.join(id).join("later"), "a commit that lands after the task opened\n").unwrap();
            g(id, &["add", "-A"]);
            g(id, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "later"]);
            assert_ne!(main_tip(id), t.bases[id]["base_commit"].as_str().unwrap(), "{id}'s branch moved after the task opened");
        }
        let opened = crate::repo_open::open_repo(&store, &p.row.id, "c").unwrap();
        assert_eq!(opened["opened"], true);
        assert_eq!(opened["base_commit"], c_opened.as_str(), "a repository first used in a later round is created at the task's opening base, never at the branch's tip by then");
        let head = crate::project::git(Path::new(opened["worktree"].as_str().unwrap()), &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(head, c_opened, "the worktree itself stands on that base");
        let after = store.task(&p.row.id).unwrap().unwrap();
        assert_eq!(after.worktrees.as_array().unwrap().len(), 2);
        assert_eq!(after.worktrees[1]["base_commit"], c_opened.as_str(), "the entry records the base the worktree was made at");
        assert_eq!(after.bases, t.bases, "opening a repository changes no recorded base");
        assert_eq!(crate::project::git(Path::new(p.input.repos[0].worktree.as_str()), &["rev-parse", "HEAD"]).unwrap(), a_opened, "the worktree that existed from the start is not touched");

        let again = crate::repo_open::open_repo(&store, &p.row.id, "c").unwrap();
        assert_eq!(again["opened"], false, "a second call changes nothing");
        assert_eq!(again["base_commit"], c_opened.as_str());
    }

    #[test]
    fn a_bot_task_records_the_base_of_its_own_branch_for_every_repository() {
        let (ws, store) = twelve_repository_workspace("api-repo-open-bot-base");
        a_bot_session(&store, "demo", "nightwatch", "251213-b0t4");
        let g = |repo: &str, args: &[&str]| crate::project::git(&ws.join(repo), args).unwrap();
        g("c", &["checkout", "-q", "-b", "bot/nightwatch"]);
        std::fs::write(ws.join("c").join("own"), "the bot's own work\n").unwrap();
        g("c", &["add", "-A"]);
        g("c", &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "own"]);
        let own = g("c", &["rev-parse", "refs/heads/bot/nightwatch"]);
        assert_ne!(own, g("c", &["rev-parse", "refs/heads/main"]), "the bot's branch is ahead of the declared one");
        let mut by_bot = new_task(Vec::new());
        by_bot.created_by = "nightwatch".into();
        by_bot.owner = Some("nightwatch".into());
        let p = prepare_task(&store, by_bot).unwrap();
        let t = store.task(&p.row.id).unwrap().unwrap();
        assert_eq!(t.bases["c"], json!({"branch": "bot/nightwatch", "base_commit": own}), "a bot's task records the tip of its own branch where it has one");
        let b_main = g("b", &["rev-parse", "refs/heads/main"]);
        assert_eq!(t.bases["b"], json!({"branch": "bot/nightwatch", "base_commit": b_main}), "where the bot has no branch of its own, the recorded base is the declared branch's tip, on the branch the task lands on, as the first worktree would have been");
        let opened = crate::repo_open::open_repo(&store, &p.row.id, "c").unwrap();
        assert_eq!((opened["branch"].as_str().unwrap(), opened["base_commit"].as_str().unwrap()), ("bot/nightwatch", own.as_str()));
    }

    #[tokio::test]
    async fn a_repository_first_opened_on_a_merge_ticket_lands_where_the_ticket_lands() {
        let (ws, store) = twelve_repository_workspace("api-merge-ticket-one-base");
        a_bot_session(&store, "demo", "nightwatch", "261213-b0t5");
        let g = |repo: &str, args: &[&str]| crate::project::git(&ws.join(repo), args).unwrap();
        g("a", &["checkout", "-q", "-b", "bot/nightwatch"]);
        std::fs::write(ws.join("a").join("own"), "the bot's work\n").unwrap();
        g("a", &["add", "-A"]);
        g("a", &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "own"]);
        let c_opened = g("c", &["rev-parse", "refs/heads/main"]);
        let store = store.reopen().unwrap();
        let state = a_quiet_api_state(ws.parent().unwrap(), store.clone()).await;
        let opened_ticket = crate::api::open_merge(&state, "demo", "nightwatch", None, "nightwatch", None).await;
        let e = opened_ticket.expect_err("the quiet state starts no workflow; the ticket is stored before that");
        assert_eq!(e.code, "temporal", "{}", e.message);
        let id = crate::store::Store::tasks(&store, Some("demo"), None, 100).unwrap().into_iter().find(|t| t.workflow == crate::types::MERGE_WORKFLOW_NAME).unwrap().id;
        let t = store.task(&id).unwrap().unwrap();
        assert_eq!(t.worktrees[0]["repo"], "a", "the ticket's worktrees are the repositories its branch exists in");
        assert_eq!(t.worktrees[0]["branch"], "main");
        assert_eq!(t.bases["c"], json!({"branch": "main", "base_commit": c_opened}), "a merge ticket records the base of the declared branch it lands on, for every repository");

        std::fs::write(ws.join("c").join("later"), "a landing after the ticket opened\n").unwrap();
        g("c", &["add", "-A"]);
        g("c", &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "later"]);
        assert_ne!(g("c", &["rev-parse", "refs/heads/main"]), c_opened, "the branch moved after the ticket opened");
        let opened = crate::repo_open::open_repo(&store, &id, "c").unwrap();
        assert_eq!(
            (opened["branch"].as_str().unwrap(), opened["base_commit"].as_str().unwrap()),
            ("main", c_opened.as_str()),
            "a repository first opened later lands where the ticket's first worktrees land, at the base the ticket opened at"
        );
        let _ = std::fs::remove_dir_all(ws.parent().unwrap());
    }

    #[test]
    fn a_task_that_records_no_base_opens_a_repository_at_the_branch_tip() {
        let (ws, store) = twelve_repository_workspace("api-repo-open-no-base");
        let row = a_task_that_records_no_worktree("261213-n0bS", "host", None);
        store.insert_task(&row).unwrap();
        let row_bases = store.task(&row.id).unwrap().unwrap().bases;
        assert!(row_bases.is_null() || row_bases.as_object().is_some_and(|o| o.is_empty()), "a task that opened before bases were recorded has none: {row_bases}");
        std::fs::write(ws.join("c").join("later"), "later\n").unwrap();
        crate::project::git(&ws.join("c"), &["add", "-A"]).unwrap();
        crate::project::git(&ws.join("c"), &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "later"]).unwrap();
        let opened = crate::repo_open::open_repo(&store, &row.id, "c").unwrap();
        let tip = crate::project::git(&ws.join("c"), &["rev-parse", "refs/heads/main"]).unwrap();
        assert_eq!(opened["base_commit"], tip.as_str(), "a task that opened before bases were recorded still opens a repository, at the branch's tip");
    }

    #[test]
    fn a_repository_opened_after_a_hand_over_lands_where_the_task_was_opened() {
        let (_ws, store) = twelve_repository_workspace("api-repo-open-handover");
        a_bot_session(&store, "demo", "nightwatch", "251130-b0t1");
        let p = prepare_task(&store, new_task(Vec::new())).unwrap();
        assert_eq!(p.row.worktrees[0]["branch"], "main", "a person's task lands on the project's declared branch");
        store.assign_owner(&p.row.id, Some("nightwatch"), &json!({"actor": "host", "from": null, "to": "nightwatch", "line": "nightwatch took this task"})).unwrap();
        let opened = crate::repo_open::open_repo(&store, &p.row.id, "c").unwrap();
        assert_eq!(opened["opened"], true);
        assert_eq!(opened["branch"], "main", "a repository opened after the hand-over lands where the task was opened, never on the branch of the bot that owns it now");
        let t = store.task(&p.row.id).unwrap().unwrap();
        let branches: Vec<&str> = t.worktrees.as_array().unwrap().iter().map(|w| w["branch"].as_str().unwrap()).collect();
        assert_eq!(branches, vec!["main", "main"], "the task's repositories land on one kind of branch, not a mix");
        assert!(!crate::activities::lands_on_a_bot_branch(&t), "no repository of it lands on a bot branch, so the land and rebase steps treat none as one");
        assert_eq!(crate::activities::signing_owner(&t), Some("nightwatch"), "the bot it was handed to still signs the landing");
        assert_eq!(crate::activities::landing_target(&store, &p.row.id, "c", "bot/nightwatch"), "main", "and the landing reads the row's branch, never the owner");
    }

    #[test]
    fn a_repository_opened_later_on_a_bots_task_lands_on_the_branch_the_task_records_whoever_owns_it() {
        let (_ws, store) = twelve_repository_workspace("api-repo-open-bot-branch");
        a_bot_session(&store, "demo", "nightwatch", "251130-b0t2");
        let mut opened_by_the_bot = new_task(Vec::new());
        opened_by_the_bot.created_by = "nightwatch".into();
        opened_by_the_bot.owner = Some("nightwatch".into());
        let p = prepare_task(&store, opened_by_the_bot).unwrap();
        assert_eq!(p.row.worktrees[0]["branch"], "bot/nightwatch");
        let own = crate::repo_open::open_repo(&store, &p.row.id, "c").unwrap();
        assert_eq!(own["branch"], "bot/nightwatch", "a bot's own task opens another repository on its own branch");
        store.assign_owner(&p.row.id, None, &json!({"actor": "host", "from": "nightwatch", "to": null, "line": "you took this back from nightwatch"})).unwrap();
        let handed_back = crate::repo_open::open_repo(&store, &p.row.id, "d").unwrap();
        assert_eq!(handed_back["branch"], "bot/nightwatch", "taking a task back changes who owns it, never where it lands");
        let t = store.task(&p.row.id).unwrap().unwrap();
        assert!(crate::activities::lands_on_a_bot_branch(&t), "every repository of it lands on the bot's branch");
        assert_eq!(crate::activities::signing_owner(&t), None, "and nobody signs it any more");
    }

    #[test]
    fn a_repository_opened_on_a_task_that_records_no_worktree_lands_where_its_opener_lands() {
        let (_ws, store) = twelve_repository_workspace("api-repo-open-nowhere");
        a_bot_session(&store, "demo", "nightwatch", "251130-b0t3");
        let bots = a_task_that_records_no_worktree("261212-b0tN", "nightwatch", Some("nightwatch"));
        store.insert_task(&bots).unwrap();
        let persons = a_task_that_records_no_worktree("261212-pErN", "host", None);
        store.insert_task(&persons).unwrap();
        assert_eq!(crate::repo_open::open_repo(&store, &bots.id, "c").unwrap()["branch"], "bot/nightwatch", "a task a bot's session opened lands on its branch, never on the project's declared branch");
        assert_eq!(crate::repo_open::open_repo(&store, &persons.id, "c").unwrap()["branch"], "main", "a task a person opened lands on the project's declared branch");
        assert_eq!(crate::activities::signing_owner(&store.task(&persons.id).unwrap().unwrap()), None);
        assert_eq!(crate::activities::signing_owner(&store.task(&bots.id).unwrap().unwrap()), Some("nightwatch"));
    }

    #[test]
    fn the_root_file_paths_stay_in_the_project_and_never_enter_sandbar() {
        let d = crate::test_dir("api-root-paths");
        let ws = d.join("ws");
        std::fs::create_dir_all(ws.join("knowledge")).unwrap();
        std::fs::create_dir_all(ws.join("app/src")).unwrap();
        std::fs::create_dir_all(ws.join(".sandbar/runs/261202-abcd")).unwrap();
        std::fs::write(ws.join("README.md"), "root\n").unwrap();
        std::fs::write(ws.join("knowledge/AGENTS.md"), "map\n").unwrap();
        std::os::unix::fs::symlink("knowledge/AGENTS.md", ws.join("AGENTS.md")).unwrap();
        std::os::unix::fs::symlink("knowledge/sandbar.project", ws.join("sandbar.project")).unwrap();
        std::os::unix::fs::symlink(".sandbar", ws.join("tasks-link")).unwrap();
        let loaded = loaded_at(&ws);

        let readme = root_path(&loaded, "README.md").unwrap();
        assert_eq!(readme, ws.canonicalize().unwrap().join("README.md"));
        assert_eq!(root_path(&loaded, "AGENTS.md").unwrap(), ws.canonicalize().unwrap().join("knowledge/AGENTS.md"));
        assert!(root_path(&loaded, "app/src").is_ok(), "a root-relative path into a repository is still inside the project root");

        let outside = root_path(&loaded, "../elsewhere").unwrap_err();
        assert_eq!(outside.status, StatusCode::BAD_REQUEST);
        assert_eq!(outside.code, "path-outside-project");
        let absolute = root_path(&loaded, "/etc/passwd").unwrap_err();
        assert_eq!(absolute.code, "path-outside-project");

        for p in [".sandbar", ".sandbar/runs/261202-abcd", "app/../.sandbar/x", "tasks-link/runs/261202-abcd/x"] {
            let e = root_path(&loaded, p).unwrap_err();
            assert_eq!(e.code, "path-under-sandbar", "{p}");
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
        }

        let entries = crate::files::list(&root_path(&loaded, "").unwrap()).unwrap();
        let entries: Vec<crate::files::Entry> = entries.into_iter().filter(|e| e.name != ".sandbar").collect();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["app", "knowledge", "tasks-link", "AGENTS.md", "README.md", "sandbar.project"]);
        assert!(entries.iter().find(|e| e.name == "AGENTS.md").unwrap().link);
        assert!(entries.iter().find(|e| e.name == "README.md").is_some_and(|e| !e.link));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_project_view_names_the_base_file_and_the_overrides() {
        let ws = workspace_with_root_file("api-project-view-overrides", "first-model");
        let root = ws.join("sandbar.project");
        let v = project_view(&project::load_workspace(&ws).unwrap());
        assert_eq!(v["file"], json!(ws.join("app/sandbar.project").canonicalize().unwrap().to_string_lossy()));
        assert_eq!(v["repo"], "app");
        assert_eq!(v["commit"], json!(crate::project::git(&ws.join("app"), &["rev-parse", "HEAD"]).unwrap()));
        assert_eq!(v["branch"], "main");
        assert_eq!(
            v["overrides"],
            json!([{"file": ws.join("sandbar.project").canonicalize().unwrap().to_string_lossy(), "repo": null, "commit": null, "keys": ["roles.developer.model"]}])
        );
        assert_eq!(v["roles"]["developer"]["model"], "first-model", "the summary shows the model as merged");
        assert_eq!(v["roles"]["developer"]["permission"], "workspace-write");
        assert_eq!(v["roles"]["developer"]["builtin"], true);
        assert_eq!(v["roles"]["developer"]["declared_in"], json!(ws.join("app/sandbar.project").canonicalize().unwrap().to_string_lossy()));
        assert_eq!(v["roles"]["bot"]["builtin"], true);
        assert!(v["roles"]["bot"].get("declared_in").is_none(), "the built-in bot role is offered without a project entry");
        assert_eq!(v["project"]["roles"]["developer"]["prompt"], "roles/developer.md");
        assert_eq!(v["project"]["name"], "demo");

        std::fs::write(ws.join("app/second.project"), "[roles.developer]\nthinking = \"high\"\n").unwrap();
        std::fs::write(&root, "include = [\"app/sandbar.project\", \"app/second.project\"]\n\n[roles.developer]\nmodel = \"first-model\"\n").unwrap();
        let v = project_view(&project::load_workspace(&ws).unwrap());
        let app_head = crate::project::git(&ws.join("app"), &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(
            v["overrides"],
            json!([
                {"file": ws.join("app/second.project").canonicalize().unwrap().to_string_lossy(), "repo": "app", "commit": app_head, "keys": ["roles.developer.thinking"]},
                {"file": root.canonicalize().unwrap().to_string_lossy(), "repo": null, "commit": null, "keys": ["roles.developer.model"]},
            ])
        );
        assert_eq!(v["roles"]["developer"]["thinking"], "high", "the summary shows the chain's result");
        assert_eq!(v["roles"]["developer"]["model"], "first-model");

        std::fs::remove_file(&root).unwrap();
        std::os::unix::fs::symlink("app/sandbar.project", &root).unwrap();
        let v = project_view(&project::load_workspace(&ws).unwrap());
        assert_eq!(v["overrides"], json!([]));
        assert_eq!(v["roles"]["developer"]["model"], "repo-model");
        let _ = std::fs::remove_dir_all(ws.parent().unwrap());
    }

    #[test]
    fn a_root_file_model_edit_reaches_the_next_task_and_a_created_task_keeps_its_model() {
        let ws = workspace_with_root_file("api-root-model-edit", "first-model");
        let root = ws.join("sandbar.project");

        let first = task_roles(&project::load_workspace(&ws).unwrap(), &json!({})).unwrap();
        let first_input = serde_json::to_value(&first).unwrap();
        assert_eq!(first_input["model"], "first-model");
        assert_eq!(first_input["role"], "developer");
        assert_eq!(first_input["role_prompt"], "the task role prompt\n");
        assert_eq!(first_input["permission"], "workspace-write");
        assert_eq!(first_input["fallback"], json!(["deepseek-v4-flash"]), "the created task carries the role's chain");

        std::fs::write(&root, "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"second-model\"\n").unwrap();
        assert_eq!(crate::project::git(&ws.join("app"), &["status", "--porcelain"]).unwrap(), "", "the edit touched no tracked file");

        let second = task_roles(&project::load_workspace(&ws).unwrap(), &json!({})).unwrap();
        assert_eq!(second.model, "second-model");
        assert_eq!((second.role_prompt.as_str(), second.permission.as_str()), ("the task role prompt\n", "workspace-write"));
        let mine = task_roles(&project::load_workspace(&ws).unwrap(), &json!({"developer": "mine"})).unwrap();
        assert_eq!(mine.model, "mine");

        let stored: Value = serde_json::from_str(&serde_json::to_string(&first_input).unwrap()).unwrap();
        assert_eq!(stored["model"], "first-model");
        assert_eq!(first.model, "first-model");

        let _ = std::fs::remove_dir_all(ws.parent().unwrap());
    }

    #[test]
    fn a_refused_removal_names_the_tasks_and_the_way_out() {
        let ids = vec!["261202-aaaa".to_string(), "261202-bbbb".to_string()];
        let open = removal_refusal("demo", "/workspaces/demo", &ids, None);
        assert!(open.contains("261202-aaaa, 261202-bbbb"), "{open}");
        assert!(open.contains("close or cancel them first, or pass --force"), "{open}");
        assert!(!open.contains("without history"), "{open}");
        let gone = removal_refusal("demo", "/workspaces/demo", &ids, Some("workspace /workspaces/demo is gone"));
        assert!(gone.contains("261202-aaaa"), "{gone}");
        assert!(gone.contains("/workspaces/demo can no longer be loaded (workspace /workspaces/demo is gone)"), "{gone}");
        assert!(gone.contains("?force=true"), "{gone}");
        assert!(gone.contains("without history"), "{gone}");
    }

    #[test]
    fn only_a_live_agent_or_review_round_takes_a_stop() {
        let round = json!({"state": "running", "round_active": true});
        assert!(stops_a_round("running", Some(&round)), "a developer round polls the stop marker");
        let rework = json!({"state": "rework", "round_active": true});
        assert!(stops_a_round("rework", Some(&rework)), "a rework round is still a round");
        assert!(stops_a_round("running", Some(&json!({"state": "running", "round_active": true}))), "a review round runs in state running");

        let land_only = json!({"state": "running", "detail": "land-only: repository app", "reds": [], "waiting_approval": false});
        assert!(!stops_a_round("running", Some(&land_only)), "land-only has no stop reader");
        let changed = json!({"state": "running", "detail": "changed", "round_active": false});
        assert!(!stops_a_round("running", Some(&changed)), "the changed step is not a round");
        assert!(!stops_a_round("running", None), "a ledger fallback with no workflow view has no round to stop");
        assert!(!stops_a_round("awaiting_ruling", Some(&round)), "a waiting task has no round to stop");
    }


    #[tokio::test]
    async fn the_diff_of_a_ticket_rebased_onto_ten_foreign_commits_lists_only_its_own_files_open_and_closed() {
        let f = round_fixture("api-diff-foreign");
        let g = |dir: &Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        let commit_in = |dir: &Path, msg: &str| {
            g(dir, &["add", "-A"]);
            g(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", msg]);
            g(dir, &["rev-parse", "HEAD"])
        };
        std::fs::write(f.wt.join("own.rs"), "pub fn own() {}\n").unwrap();
        let own = commit_in(&f.wt, "ticket 261202-stpX: my own file");
        let mut tip = g(&f.repo, &["rev-parse", "HEAD"]);
        for i in 0..10 {
            std::fs::write(f.repo.join(format!("foreign-{i}.rs")), format!("pub fn foreign_{i}() {{}}\n")).unwrap();
            tip = commit_in(&f.repo, &format!("ticket other {i}: a foreign commit"));
        }
        let repo = crate::activities::task_repo_targets(&f.store, &f.task).unwrap().into_iter().find(|r| r.id == "app").unwrap();
        let input = crate::types::RebaseIn { task: f.task.clone(), repo, commit: own, base_branch: Some("main".into()), round: 2 };
        let out = crate::activities::Acts::rebase_step(&f.ctx, input).unwrap();
        assert_eq!(out.outcome, "rebased", "{out:?}");
        assert_eq!(out.onto, tip, "the landing's rebase stood the branch on main's tip");
        let rebased = out.new_commit.clone().unwrap();
        let task = f.store.task(&f.task).unwrap().unwrap();
        assert_eq!(task.worktrees[0]["base_commit"], tip.as_str(), "the record followed the branch onto the tip it was rebased onto");

        let open = diff_text_of(a_quiet_api_state(&f.d, f.store.clone()).await, &f.task).await;
        assert_eq!(only_the_task_s_own_files(&open), (1, 1, true), "the open diff is the task's own file and nobody else's: {open}");

        f.store.set_worktree_commit(&f.task, "app", &rebased).unwrap();
        assert!(f.store.close_task(&f.task, "completed", 1).unwrap());
        let closed = diff_text_of(a_quiet_api_state(&f.d, f.store.clone()).await, &f.task).await;
        assert_eq!(only_the_task_s_own_files(&closed), (1, 1, true), "the closed diff is the task's own file and nobody else's: {closed}");
        assert!(!closed.contains("foreign-"), "not one of the ten foreign commits is read as this ticket's: {closed}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[test]
    fn a_bot_s_land_only_task_opens_with_its_own_branch_as_the_landing_branch_and_reads_the_main_checkouts() {
        let (ws, store) = land_only_workspace("api-land-only-bot-opens");
        a_bot_session(&store, "demo", "nightwatch", "261223-b0t1");
        let g = |repo: &str, args: &[&str]| crate::project::git(&ws.join(repo), args).unwrap();
        g("knowledge", &["checkout", "-q", "-b", "bot/nightwatch"]);
        std::fs::write(ws.join("knowledge").join("own"), "the bot's own work\n").unwrap();
        g("knowledge", &["add", "own"]);
        g("knowledge", &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "own"]);
        let own = g("knowledge", &["rev-parse", "refs/heads/bot/nightwatch"]);
        g("knowledge", &["checkout", "-q", "main"]);
        let app_head = g("app", &["rev-parse", "HEAD"]);

        let p = prepare_task(&store, a_land_only_task(Some("nightwatch"))).unwrap();
        assert!(p.land_only, "the record workflow is land-only");
        assert_eq!((p.row.owner.as_deref(), p.row.created_by.as_str()), (Some("nightwatch"), "nightwatch"));
        let targets: Vec<(&str, &str, &str, &str)> = p.input.repos.iter().map(|r| (r.id.as_str(), r.branch.as_str(), r.base_commit.as_str(), r.worktree.as_str())).collect();
        assert_eq!(targets, vec![("app", "bot/nightwatch", app_head.as_str(), std::fs::canonicalize(ws.join("app")).unwrap().to_str().unwrap()), ("knowledge", "bot/nightwatch", own.as_str(), std::fs::canonicalize(ws.join("knowledge")).unwrap().to_str().unwrap())], "every declared repository's main checkout is read, and the landing branch is the bot's own, at the tip that branch has or the declared one where it has none: {targets:?}");
        assert_eq!(p.input.base_branches, BTreeMap::from([("app".to_owned(), "main".to_owned()), ("knowledge".to_owned(), "main".to_owned())]), "the declared branches are still what the task knows as the project's");
        assert_eq!(p.row.bases["app"], json!({"branch": "bot/nightwatch", "base_commit": app_head}));
        assert_eq!(p.row.bases["knowledge"], json!({"branch": "bot/nightwatch", "base_commit": own}));
        let recorded: Vec<Value> = p.row.worktrees.as_array().unwrap().clone();
        assert_eq!(recorded.iter().map(|w| (w["repo"].as_str().unwrap(), w["branch"].as_str().unwrap())).collect::<Vec<_>>(), vec![("app", "bot/nightwatch"), ("knowledge", "bot/nightwatch")], "the row records the landing branch fixed at open: {recorded:?}");
        assert!(!ws.join(".sandbar/runs").join(&p.row.id).join(format!("{}-app", p.row.id)).exists(), "a land-only task makes no worktree");
        assert_eq!(g("app", &["symbolic-ref", "--short", "HEAD"]), "main", "the main checkout is not touched at open");
        assert_eq!(g("knowledge", &["symbolic-ref", "--short", "HEAD"]), "main");
    }

    #[test]
    fn a_bot_s_land_only_task_whose_branch_does_not_exist_yet_starts_at_the_declared_tip() {
        let (ws, store) = land_only_workspace("api-land-only-bot-fresh");
        a_bot_session(&store, "demo", "nightwatch", "261223-b0t2");
        let head = crate::project::git(&ws.join("app"), &["rev-parse", "HEAD"]).unwrap();
        let p = prepare_task(&store, a_land_only_task(Some("nightwatch"))).unwrap();
        assert_eq!((p.input.repos[0].branch.as_str(), p.input.repos[0].base_commit.as_str()), ("bot/nightwatch", head.as_str()), "no bot branch yet: the base is the declared branch's tip");
    }

    #[test]
    fn a_person_s_land_only_task_opens_as_before_on_the_declared_branch() {
        let (ws, store) = land_only_workspace("api-land-only-person-opens");
        let head = crate::project::git(&ws.join("app"), &["rev-parse", "HEAD"]).unwrap();
        let p = prepare_task(&store, a_land_only_task(None)).unwrap();
        assert!(p.land_only);
        assert_eq!(p.row.owner, None);
        assert_eq!((p.input.repos[0].id.as_str(), p.input.repos[0].branch.as_str(), p.input.repos[0].base_commit.as_str(), p.input.repos[0].worktree.as_str()), ("app", "main", head.as_str(), std::fs::canonicalize(ws.join("app")).unwrap().to_str().unwrap()), "a person's landing is the checkout's own branch");
        assert_eq!(p.row.bases["app"], json!({"branch": "main", "base_commit": head}));
        assert_eq!(p.row.worktrees[0]["branch"], "main");
    }

    #[test]
    fn a_bot_s_land_only_task_is_refused_by_name_when_the_project_declares_the_bot_s_own_branch_as_its_landing_branch() {
        let (ws, store) = land_only_workspace("api-land-only-bot-declared");
        let declaration = std::fs::read_to_string(ws.join("knowledge/sandbar.project")).unwrap().replace("id = \"app\"\nbranch = \"main\"", "id = \"app\"\nbranch = \"bot/nightwatch\"");
        std::fs::write(ws.join("knowledge/sandbar.project"), declaration).unwrap();
        let loaded = crate::project::load_workspace(&ws).unwrap();
        let wf = loaded.project.workflows["record"].clone();
        let r = creation_refusal(&loaded, "record", &wf, Some("nightwatch"), "").expect("a bot's task never lands on the project's declared branch, whatever that branch is called");
        assert_eq!((r.status, r.code), (StatusCode::FORBIDDEN, "bot-lands-on-its-branch"));
        assert!(r.message.contains("app") && r.message.contains("bot/nightwatch"), "{}", r.message);
        assert!(creation_refusal(&loaded, "record", &wf, None, "").is_none(), "a person's land-only on that declared branch is the person's");
        let _ = store;
    }
