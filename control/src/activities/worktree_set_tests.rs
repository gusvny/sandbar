    use super::*;
    use crate::store::TaskRow;

    fn git(dir: &Path, args: &[&str]) -> String {
        crate::project::git(dir, args).unwrap()
    }

    fn commit(dir: &Path, text: &str) -> String {
        std::fs::write(dir.join("f"), text).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", text]);
        git(dir, &["rev-parse", "HEAD"])
    }

    #[test]
    fn a_landing_with_three_worktrees_commits_only_the_one_with_changes_and_the_merge_candidate_measures_only_that_one() {
        let d = crate::test_dir("activities-worktree-set");
        let ws = d.join("ws");
        let task = "261208-sEt1";
        let task_dir = ws.join(".sandbar/runs").join(task);
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
        let mut entries = Vec::new();
        let mut bases = BTreeMap::new();
        for id in ["app", "lib", "docs"] {
            let repo = ws.join(id);
            std::fs::create_dir_all(&repo).unwrap();
            git(&repo, &["init", "-q", "-b", "main"]);
            let base = commit(&repo, "one");
            let wt = crate::types::task_worktree_dir(&task_dir, task, id);
            crate::worktrees::create(&repo, &wt, &base).unwrap();
            bases.insert(id.to_owned(), base.clone());
            entries.push(json!({"repo": id, "branch": "bot/nightwatch", "base_commit": base, "commit": null}));
        }
        std::fs::write(
            ws.join("app/sandbar.project"),
            "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[[repositories]]\nid = \"lib\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[[repositories]]\nid = \"docs\"\nbranch = \"main\"\nmode = \"fast-forward\"\n",
        )
        .unwrap();
        std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
        store.insert_task(&TaskRow {
            id: task.into(), project: "demo".into(), created_by: "nightwatch".into(), owner: Some("nightwatch".into()), created_at: crate::store::now(),
            tags: json!([]), title: "t".into(), desc: "d".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "quickdev".into(), workflow_id: Some("wf".into()), worktrees: json!(entries), rounds: 0, close_state: None,
            modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let lib_wt = crate::types::task_worktree_dir(&task_dir, task, "lib");
        commit(&lib_wt, "two");

        let targets = task_repo_targets(&store, task).unwrap();
        assert_eq!(targets.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["app", "lib", "docs"], "every worktree is listed, touched or not");
        let (changed, trees) = changed_of(&targets).unwrap();
        assert_eq!(changed.keys().cloned().collect::<Vec<_>>(), vec!["lib"], "only the changed worktree lands");
        assert_eq!(trees.len(), 1);

        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.join("home") };
        let repo = targets.iter().find(|r| r.id == "lib").unwrap().clone();
        let summary = BTreeMap::from([
            ("What".to_owned(), "Change lib".to_owned()),
            ("Why".to_owned(), "It is the task".to_owned()),
            ("Evidence".to_owned(), crate::history::NO_VERIFICATION_NOTE.to_owned()),
            ("Rulings".to_owned(), "none".to_owned()),
            ("Leftovers".to_owned(), "none".to_owned()),
        ]);
        crate::activities::rebase::create_branch(&lib_wt, "bot/nightwatch", &bases["lib"]).unwrap();
        let landed = Acts::land_step(&ctx, "run-1", LandIn {
            task: task.into(), repo, commit: changed["lib"].clone(), summary, receipt: Value::Null, verifications: Vec::new(),
            run_dir: task_dir.join("run").to_string_lossy().into_owned(), reds: Vec::new(), round_commit: None, worktree_commit: None, earned_on: None,
        }).unwrap();
        assert_eq!(landed.landed["repo"], "lib");
        assert_eq!(git(&ws.join("app"), &["rev-parse", "refs/heads/main"]), bases["app"], "an unchanged worktree lands nothing");
        assert_eq!(git(&ws.join("docs"), &["rev-parse", "refs/heads/main"]), bases["docs"], "an untouched worktree lands nothing");
        assert_eq!(git(&ws.join("lib"), &["rev-parse", "refs/heads/bot/nightwatch"]), landed.landed["commit"].as_str().unwrap());
        assert_eq!(git(&ws.join("lib"), &["rev-parse", "refs/heads/main"]), bases["lib"], "a bot's task lands on its own branch, never on the project's");
        for id in ["app", "docs"] {
            assert!(crate::project::git(&ws.join(id), &["rev-parse", "--verify", "--quiet", "refs/heads/bot/nightwatch"]).is_err(), "{id}: nothing landed there, so the bot has no branch there");
        }
        let row = store.task(task).unwrap().unwrap();
        assert_eq!(row.worktrees.as_array().unwrap().len(), 3, "the set only grows");
        assert!(row.worktrees[0]["commit"].is_null() && row.worktrees[2]["commit"].is_null(), "the untouched ones record no commit");
        assert_eq!(row.worktrees[1]["commit"], landed.landed["commit"]);

        let loaded = crate::project::load_workspace(&ws).map_err(|r| r.to_string()).unwrap();
        let candidates = crate::api::merge_candidates(&loaded, &ws, "bot/nightwatch").unwrap();
        assert_eq!(candidates.iter().map(|(r, _, _)| r.id.as_str()).collect::<Vec<_>>(), vec!["lib"], "the merge candidate is the repository the bot actually has a branch in");
        let ticket_worktrees: Vec<Value> = candidates
            .iter()
            .map(|(r, source_commit, target_tip)| json!({"repo": r.id, "branch": r.branch, "base_commit": target_tip, "commit": null, "merge_source": "bot/nightwatch", "merge_source_commit": source_commit}))
            .collect();
        let ticket = TaskRow {
            id: "261208-mErG".into(), project: "demo".into(), created_by: "host".into(), owner: Some("nightwatch".into()), created_at: crate::store::now(),
            tags: json!(["merge"]), title: "merge bot/nightwatch".into(), desc: "d".into(), spec_files: json!([]), model_overrides: Value::Null,
            workflow: crate::types::MERGE_WORKFLOW_NAME.into(), workflow_id: Some("task-261208-mErG".into()),
            worktrees: json!(ticket_worktrees), rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        };
        store.insert_task(&ticket).unwrap();
        let distance = crate::api::merge_load(&store, &store.task("261208-mErG").unwrap().unwrap()).distance;
        assert_eq!(
            json!(distance),
            json!([{"repo": "lib", "target": "main", "source": "bot/nightwatch", "ahead": 1, "behind": 0}]),
            "the two untouched worktrees are no row of the distance"
        );
        let _ = std::fs::remove_dir_all(d);
    }
