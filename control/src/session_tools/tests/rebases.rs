    use super::*;

    #[tokio::test]
    async fn resolve_rebase_finishes_a_conflicted_rebase_of_the_bots_own_task() {
        let f = bot_fixture("session-tools-bot-resolve-rebase");
        let (worktree, tip, approved) = mid_rebase_as(&f, "261205-ownT", true, Some("bot/nightwatch"));
        f.store.set_worktrees("261205-ownT", &[json!({"repo": "app", "branch": "bot/nightwatch", "base_commit": approved, "commit": null})]).unwrap();
        let repo = f.d.join("ws/app");
        let head_before = git_at(&worktree, &["rev-parse", "HEAD"]);
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        let v = ctx.run(&BotActionArgs::ResolveRebase { task: "261205-ownT".into() }).await.unwrap();
        assert_eq!((v["action"].as_str(), v["task"].as_str(), v["outcome"].as_str(), v["by"].as_str()), (Some("resolve_rebase"), Some("261205-ownT"), Some("rebased"), Some("nightwatch")), "{v}");
        let one = &v["worktrees"][0];
        assert_eq!(v["worktrees"].as_array().unwrap().len(), 1, "one worktree, one rebase");
        assert_eq!((one["repo"].as_str(), one["worktree"].as_str(), one["outcome"].as_str(), one["onto"].as_str()), (Some("app"), Some(canon(&worktree).as_str()), Some("rebased"), Some(tip.as_str())), "{one}");
        assert_eq!((one["old_commit"].as_str(), one["conflicts"].as_array().unwrap().len()), (Some(approved.as_str()), 0), "{one}");
        let head = git_at(&worktree, &["rev-parse", "HEAD"]);
        assert_eq!(one["new_commit"], head.as_str(), "{one}");
        assert_eq!(one["head_descends_from_onto"], true, "{one}");
        assert_ne!(head, head_before, "the rebase went on from where it had stopped");
        assert!(!crate::activities::rebase::in_progress(&worktree).unwrap(), "the rebase is over");
        assert!(crate::activities::rebase::is_descendant(&worktree, &tip, &head).unwrap(), "HEAD descends from the branch it rebased onto");
        assert_eq!(git_at(&worktree, &["rev-parse", "HEAD~1"]), tip, "the task's commit, on main's tip");
        assert_eq!(git_at(&worktree, &["status", "--porcelain"]), "", "nothing left staged or modified");
        assert_eq!(std::fs::read_to_string(worktree.join("f")).unwrap(), "resolved: both sides\n", "the resolution the round staged is what was committed");
        assert_eq!(std::fs::read_to_string(worktree.join("task-only")).unwrap(), "the task's own\n");
        assert_eq!(std::fs::read_to_string(worktree.join("only-main")).unwrap(), format!("from main of 261205-ownT\n"), "main's own change came with the tip");
        assert_eq!(git_at(&worktree, &["log", "-1", "--format=%an <%ae>%n%cn"]).lines().collect::<Vec<_>>(), vec!["t <t@x>", "sandbar-control"], "the author is kept; the control plane commits");
        assert_eq!(git_at(&worktree, &["rev-parse", "--abbrev-ref", "HEAD"]), "bot/nightwatch", "still on the task's branch");
        assert_eq!(git_at(&repo, &["rev-parse", "refs/heads/bot/nightwatch"]), head, "the task's branch is at the rebased work");
        assert_eq!(git_at(&repo, &["rev-parse", "refs/heads/main"]), tip, "main did not move");
        assert_eq!(git_at(&repo, &["branch", "--format=%(refname:short)"]).lines().collect::<Vec<_>>(), vec!["bot/nightwatch", "main"], "no other branch was made");
        assert_eq!(git_at(&worktree, &["cat-file", "-t", &approved]).trim(), "commit", "the approved commit still exists");
        let t = f.store.task("261205-ownT").unwrap().unwrap();
        assert_eq!((t.worktrees[0]["branch"].as_str(), t.owner.as_deref()), (Some("bot/nightwatch"), Some("nightwatch")), "the task row is the run's to write");
        assert_eq!(t.worktrees[0]["base_commit"], tip.as_str(), "the recorded base follows the branch onto the tip resolve_rebase brought it onto");
        std::fs::write(worktree.join("after"), "the round's next step\n").unwrap();
        let next = crate::activities::land_only::commit_all(&worktree, "ticket 261205-ownT: the round went on").unwrap();
        assert_eq!(git_at(&worktree, &["rev-parse", "HEAD~1"]), head, "on the rebased tip");
        assert!(crate::activities::rebase::is_descendant(&worktree, &tip, &next).unwrap(), "and still on the branch");
        assert!(v["line_error"].is_null(), "{v}");
        let line = v["recorded"].as_str().unwrap();
        assert!(line.starts_with(&format!("nightwatch continued the rebase of 261205-ownT: app ran to its end (HEAD {} on top of {}), ", short(&head), short(&tip))) && ends_with_clock(line), "{line}");
        assert_eq!(lines(&f, &f.nightwatch).await, vec![line.to_owned()], "one line per action");
        assert!(f.store.activities_of("261205-ownT").unwrap().is_empty(), "no row on the task: the round's own steps are the run's");
        assert!(ctx.events.after(0).is_empty(), "nothing on the task changed for a live view");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn resolve_rebase_finishes_the_rebase_of_the_bots_own_merge_ticket_and_tells_its_run() {
        let f = bot_fixture("session-tools-bot-resolve-rebase-merge");
        let (worktree, tip, approved) = mid_rebase(&f, "261205-mErG", true);
        f.store
            .set_worktrees("261205-mErG", &[json!({"repo": "app", "branch": "main", "base_commit": tip, "commit": null, "merge_source": "bot/nightwatch", "rebase_from": approved, "rebase_stopped_at": git_at(&worktree, &["rev-parse", "HEAD"])})])
            .unwrap();
        let resolving = MergeResolutionDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.resolving = resolving.clone();
        let go = |task: &str| BotActionArgs::ResolveRebase { task: task.into() };
        let v = ctx.run(&go("261205-mErG")).await.unwrap();
        assert_eq!(
            (v["action"].as_str(), v["task"].as_str(), v["outcome"].as_str(), v["merge_ticket"].as_bool(), v["by"].as_str(), v["ticket_error"].is_null()),
            (Some("resolve_rebase"), Some("261205-mErG"), Some("rebased"), Some(true), Some("nightwatch"), true),
            "{v}"
        );
        let told = resolving.told();
        assert_eq!(told.len(), 1, "the ticket's run is told once");
        assert_eq!((told[0].0.as_str(), told[0].1.outcome.as_str()), ("261205-mErG", "rebased"), "the signal carries the outcome, never a decision: {:?}", told[0]);
        assert_eq!(told[0].1.repos, v["worktrees"].as_array().unwrap().clone(), "and what each worktree reported");
        let head = git_at(&worktree, &["rev-parse", "HEAD"]);
        assert!(!crate::activities::rebase::in_progress(&worktree).unwrap(), "the rebase is over");
        assert!(crate::activities::rebase::is_descendant(&worktree, &tip, &head).unwrap(), "the candidate stands on main's tip");
        assert_eq!(std::fs::read_to_string(worktree.join("f")).unwrap(), "resolved: both sides\n", "the staged resolution is what was committed");
        assert_eq!(git_at(&worktree, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(), "HEAD", "the ticket's worktree stays detached: the ticket's run moves the branch");
        let line = v["recorded"].as_str().unwrap();
        assert!(line.starts_with(&format!("nightwatch continued the rebase of 261205-mErG: app ran to its end (HEAD {} on top of {}), ", short(&head), short(&tip))) && ends_with_clock(line), "{line}");
        assert!(f.store.activities_of("261205-mErG").unwrap().is_empty(), "no row on the ticket: its run writes its own");
        assert!(ctx.events.after(0).is_empty(), "nothing on the ticket changed for a live view");
        refused_fault_because(ctx.run(&go("261205-mErG")).await.unwrap_err(), axum::http::StatusCode::CONFLICT, "task-not-mid-rebase", &["no worktree of task 261205-mErG is mid-rebase"], "a rebase is finished here and never started");

        let (other_wt, _, _) = mid_rebase_ticket(&f, "261205-mrgO", "watcher", Some("bot/watcher"), None);
        let forbidden = axum::http::StatusCode::FORBIDDEN;
        refused_fault_because(ctx.run(&go("261205-mrgO")).await.unwrap_err(), forbidden, "merge-ticket-owned-by-another-bot", &["merge ticket 261205-mrgO is for the branch bot/watcher", "for its own branch (bot/nightwatch)"], "another bot's branch");
        assert!(crate::activities::rebase::in_progress(&other_wt).unwrap(), "another bot's rebase is left as it is");
        f.store.assign_owner("261205-mrgO", None, &json!({"actor": "host", "from": "watcher", "to": null})).unwrap();
        refused_fault_because(ctx.run(&go("261205-mrgO")).await.unwrap_err(), forbidden, "merge-ticket-owned-by-another-bot", &["merge ticket 261205-mrgO is for the branch bot/watcher"], "whoever owns the row, the branch decides");

        let (own_wt, _, _) = mid_rebase_ticket(&f, "261205-mrgH", "nightwatch", Some("bot/nightwatch"), None);
        f.store.assign_owner("261205-mrgH", None, &json!({"actor": "host", "from": "nightwatch", "to": null})).unwrap();
        let v = ctx.run(&go("261205-mrgH")).await.unwrap();
        assert_eq!((v["task"].as_str(), v["outcome"].as_str(), v["merge_ticket"].as_bool()), (Some("261205-mrgH"), Some("rebased"), Some(true)), "the ticket for its own branch is the bot's to finish, handed to a person or not: {v}");
        assert!(!crate::activities::rebase::in_progress(&own_wt).unwrap(), "the rebase ran to its end");

        let (_, _, _) = mid_rebase_ticket(&f, "261205-mrgS", "nightwatch", Some("bot/nightwatch"), Some("bot/watcher"));
        refused_fault_because(ctx.run(&go("261205-mrgS")).await.unwrap_err(), forbidden, "rebase-on-another-branch", &["moves bot/watcher, which is not the branch this task lands on there (bot/nightwatch)"], "the ticket names bot/nightwatch as its source while the rebase under way moves another branch");
        f.store.set_worktrees("261205-mrgS", &[json!({"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": null, "rebase_from": "x"})]).unwrap();
        refused_fault_because(ctx.run(&go("261205-mrgS")).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["merge ticket 261205-mrgS names no bot branch; a person finishes its rebase"], "a ticket that names no bot branch is no bot's, whoever owns it");

        let (untold_wt, _, _) = mid_rebase_ticket(&f, "261205-mrgU", "nightwatch", Some("bot/nightwatch"), None);
        ctx.resolving = MergeResolutionDouble::refusing();
        let v = ctx.run(&go("261205-mrgU")).await.unwrap();
        assert_eq!((v["outcome"].as_str(), v["merge_ticket"].as_bool()), (Some("rebased"), Some(true)), "the rebase itself is finished: {v}");
        assert!(v["ticket_error"].as_str().unwrap().contains("the rebase is finished but the merge ticket was not told: cannot send the signal"), "{}", v["ticket_error"]);
        assert!(!crate::activities::rebase::in_progress(&untold_wt).unwrap(), "and never undone");
        assert_eq!(lines(&f, &f.nightwatch).await.len(), 3, "one line per action that ran");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn open_merge_ticket_opens_the_ticket_for_the_bots_own_branch_while_its_tasks_run_and_records_the_candidate() {
        let f = bot_fixture("session-tools-bot-open-merge");
        bot_branch_ahead(&f, "nightwatch", "bot-work");
        assert!(
            f.store.activities_of("261205-runT").unwrap().iter().any(|a| a.kind == "agent" && a.status.is_none()) && f.store.task("261205-ownT").unwrap().unwrap().close_state.is_none(),
            "a task of the bot is running on the branch and another is open: the ticket opens anyway, and their landings wait for it"
        );
        let merging = MergeOpeningDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.merging = merging.clone();
        let v = ctx.run(&BotActionArgs::OpenMergeTicket { jira: None }).await.unwrap();
        assert_eq!((v["action"].as_str(), v["bot"].as_str(), v["by"].as_str()), (Some("open_merge_ticket"), Some("nightwatch"), Some("nightwatch")), "the bot's own decision, in a round it woke itself with: {v}");
        assert_eq!((v["task"]["id"].as_str(), v["task"]["branch"].as_str(), v["task"]["state"].as_str()), (Some("261207-mErG"), Some("bot/nightwatch"), Some("verifying")), "{v}");
        assert_eq!(v["task"]["candidate"], json!([{"repo": "app", "source": "bot/nightwatch", "target": "main", "commit": "0123456789abcdef"}]), "the answer names the candidate the ticket pins: {v}");
        assert_eq!(merging.opened(), vec![("demo".to_owned(), "nightwatch".to_owned())], "opened through the call POST /v1/merges uses, as the bot");
        let line = v["recorded"].as_str().unwrap();
        assert!(
            line.starts_with("nightwatch opened merge ticket 261207-mErG for bot/nightwatch, candidate app at 0123456789ab; tasks of this bot go on running and land after the ticket is decided; a person approves it") && ends_with_clock(line),
            "{line}"
        );
        assert_eq!(lines(&f, &f.nightwatch).await, vec![line.to_owned()], "one line in the bot's own session");
        assert!(f.store.activities_of("261205-mErG").unwrap().is_empty(), "no row on another ticket");
        assert!(ctx.events.after(0).is_empty(), "the opening's own events are the creation's");

        let mut told = action_ctx(&f, &f.nightwatch, RoundStarter::Person, LandDouble::made());
        told.merging = merging.clone();
        let v = told.run(&BotActionArgs::OpenMergeTicket { jira: None }).await.unwrap();
        assert_eq!((v["by"].as_str(), v["bot"].as_str()), (Some("nightwatch"), Some("nightwatch")), "in a person's round too the bot opens it as itself: {v}");
        assert_eq!(merging.opened().len(), 2);

        let mut tools_ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        tools_ctx.merging = merging.clone();
        let tools = bot_action_tools(tools_ctx);
        let ok = call_async(&tools[0], json!({"action": "open_merge_ticket"})).await.unwrap();
        assert_eq!((ok.details["action"].as_str(), ok.details["task"]["id"].as_str()), (Some("open_merge_ticket"), Some("261207-mErG")), "{}", ok.details);
        assert_eq!(ok.details["task"]["candidate"][0]["commit"], "0123456789abcdef", "the tool's answer names the candidate too: {}", ok.details);
        assert_eq!(merging.opened().len(), 3);

        let mut bare = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        bare.merging = MergeOpeningDouble::without_candidate();
        let v = bare.run(&BotActionArgs::OpenMergeTicket { jira: None }).await.unwrap();
        let line = v["recorded"].as_str().unwrap();
        assert!(line.starts_with("nightwatch opened merge ticket 261207-mErG for bot/nightwatch; a person approves it") && ends_with_clock(line), "a ticket whose answer names no candidate is recorded as before: {line}");

        let mut refused = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        refused.merging = MergeOpeningDouble::refusing("temporal", "merge ticket 261207-oooo stored but the workflow could not be started");
        let task_pr = bot_fixture("session-tools-merge-task-pr-refusal");
        task_pr.store.set_bot_delivery_mode("nightwatch", Some(&task_pr.nightwatch.project), "task-pr").unwrap();
        let task_pr_ctx = action_ctx(&task_pr, &task_pr.nightwatch, RoundStarter::Itself, LandDouble::made());
        let refused_merge = task_pr_ctx.run(&BotActionArgs::OpenMergeTicket { jira: Some("PROJ-7".into()) }).await.unwrap_err();
        assert_eq!((refused_merge.status, refused_merge.code), (axum::http::StatusCode::CONFLICT, "merge-refused"), "{refused_merge:?}");
        assert!(refused_merge.message.contains("delivery_mode=task-pr"));
        refused_fault_because(refused.run(&BotActionArgs::OpenMergeTicket { jira: None }).await.unwrap_err(), axum::http::StatusCode::CONFLICT, "temporal", &["could not be started"], "the creation's own refusal comes back in words");
        assert_eq!(lines(&f, &f.nightwatch).await.len(), 4, "a refusal records nothing");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn open_merge_ticket_is_refused_by_name_with_nothing_ahead_or_a_ticket_already_open_and_opens_while_tasks_run() {
        let f = bot_fixture("session-tools-bot-open-merge-refusals");
        let merging = MergeOpeningDouble::made();
        let mut ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        ctx.merging = merging.clone();
        let conflict = axum::http::StatusCode::CONFLICT;
        let go = || BotActionArgs::OpenMergeTicket { jira: None };

        git_at(&f.d.join("ws/app"), &["branch", "bot/nightwatch", "main"]);
        refused_fault_because(ctx.run(&go()).await.unwrap_err(), conflict, "merge-nothing-ahead", &["bot/nightwatch has nothing the project's branch lacks; there is nothing to merge"], "level with main: nothing to merge, whatever else is going on");

        bot_branch_ahead(&f, "nightwatch", "bot-work");
        f.store.set_worktrees("261205-mErG", &[json!({"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": "bot/nightwatch"})]).unwrap();
        refused_fault_because(ctx.run(&go()).await.unwrap_err(), conflict, "merge-ticket-open", &["merge ticket 261205-mErG is already open for bot/nightwatch; a person decides that one"], "one ticket for a branch at a time");
        f.store.assign_owner("261205-mErG", None, &json!({"actor": "host", "from": "nightwatch", "to": null})).unwrap();
        refused_fault_because(ctx.run(&go()).await.unwrap_err(), conflict, "merge-ticket-open", &["merge ticket 261205-mErG is already open for bot/nightwatch"], "the open one is found by its branch, whoever owns the row");
        f.store.set_worktrees("261205-mErG", &[json!({"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": "bot/heron"})]).unwrap();
        assert!(merging.opened().is_empty(), "nothing was opened by a refusal");
        assert!(lines(&f, &f.nightwatch).await.is_empty() && lines(&f, &f.watcher).await.is_empty(), "a refusal records nothing");
        assert!(ctx.events.after(0).is_empty(), "a refusal feeds no event");

        assert!(
            f.store.activities_of("261205-runT").unwrap().iter().any(|a| a.kind == "agent" && a.status.is_none()) && f.store.task("261205-ownT").unwrap().unwrap().close_state.is_none(),
            "a task of the bot on the branch is running and another is open"
        );
        let v = ctx.run(&go()).await.unwrap();
        assert_eq!((v["task"]["id"].as_str(), v["by"].as_str(), v["task"]["candidate"][0]["commit"].as_str()), (Some("261207-mErG"), Some("nightwatch"), Some("0123456789abcdef")), "with no ticket for its own branch, the bot's ticket opens while its tasks run and names its candidate: {v}");
        assert_eq!(merging.opened(), vec![("demo".to_owned(), "nightwatch".to_owned())]);

        bot_branch_ahead(&f, "watcher", "watcher-work");
        f.store.set_worktrees("261205-othR", &[json!({"repo": "app", "branch": "bot/watcher", "base_commit": "b", "commit": null})]).unwrap();
        let mut watcher = action_ctx(&f, &f.watcher, RoundStarter::Itself, LandDouble::made());
        watcher.merging = merging.clone();
        let v = watcher.run(&go()).await.unwrap();
        assert_eq!((v["task"]["branch"].as_str(), v["task"]["candidate"][0]["source"].as_str()), (Some("bot/watcher"), Some("bot/watcher")), "another bot opens the ticket for its own branch with its own task running: {v}");
        assert_eq!(merging.opened(), vec![("demo".to_owned(), "nightwatch".to_owned()), ("demo".to_owned(), "watcher".to_owned())]);
        let chat = action_ctx(&f, &f.person, RoundStarter::Person, LandDouble::made());
        refused_fault_because(chat.run(&go()).await.unwrap_err(), axum::http::StatusCode::FORBIDDEN, "bot-action-not-a-bot", &["is not a bot session"], "a person's session has no branch");
        assert_eq!(lines(&f, &f.nightwatch).await.len(), 1, "one line per opening");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn resolve_rebase_goes_on_reports_a_later_conflict_and_then_finishes() {
        let f = bot_fixture("session-tools-bot-resolve-rebase-twice");
        let (worktree, tip, approved) = mid_rebase_twice(&f, "261205-ownT");
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        let v = ctx.run(&BotActionArgs::ResolveRebase { task: "261205-ownT".into() }).await.unwrap();
        assert_eq!(v["outcome"], "conflict", "{v}");
        let one = &v["worktrees"][0];
        assert_eq!(
            (one["outcome"].as_str(), one["conflicts"].clone(), one["new_commit"].clone(), one["onto"].as_str()),
            (Some("conflict"), json!(["k"]), Value::Null, Some(tip.as_str())),
            "{one}"
        );
        assert_eq!(one["old_commit"], approved.as_str(), "{one}");
        let applied = git_at(&worktree, &["rev-parse", "HEAD"]);
        assert!(one["reason"].as_str().unwrap().contains(&format!("stopped again at a conflict in: k; HEAD is the last commit applied ({applied})")), "{one}");
        assert!(crate::activities::rebase::in_progress(&worktree).unwrap(), "the rebase is still under way");
        assert_eq!(git_at(&worktree, &["rev-parse", "HEAD~1"]), tip, "the first commit was applied on the tip");
        assert!(v["line_error"].is_null(), "{v}");
        let first_line = v["recorded"].as_str().unwrap();
        assert!(first_line.starts_with("nightwatch continued the rebase of 261205-ownT: app stopped again at a conflict in k, ") && ends_with_clock(first_line), "{first_line}");

        std::fs::write(worktree.join("k"), "resolved k\n").unwrap();
        git_at(&worktree, &["add", "k"]);
        let tools = bot_action_tools(action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made()));
        let ok = call_async(&tools[0], json!({"action": "resolve_rebase", "task": "261205-ownT"})).await.unwrap();
        assert_eq!((ok.details["action"].as_str(), ok.details["outcome"].as_str()), (Some("resolve_rebase"), Some("rebased")), "{}", ok.details);
        let head = git_at(&worktree, &["rev-parse", "HEAD"]);
        assert_eq!((ok.details["worktrees"][0]["new_commit"].as_str(), ok.details["worktrees"][0]["head_descends_from_onto"].as_bool()), (Some(head.as_str()), Some(true)));
        assert!(!crate::activities::rebase::in_progress(&worktree).unwrap(), "the rebase is over");
        assert!(crate::activities::rebase::is_descendant(&worktree, &tip, &head).unwrap(), "HEAD descends from the branch it rebased onto");
        assert_eq!(git_at(&worktree, &["log", "--format=%s", &format!("{tip}..{head}")]).lines().collect::<Vec<_>>(), vec!["the second commit", "the first commit"], "both of the task's commits, oldest first, on the tip");
        assert_eq!(git_at(&worktree, &["status", "--porcelain"]), "");
        assert_eq!(std::fs::read_to_string(worktree.join("f")).unwrap(), "resolved one\n");
        assert_eq!(std::fs::read_to_string(worktree.join("k")).unwrap(), "resolved k\n");

        let r = ctx.run(&BotActionArgs::ResolveRebase { task: "261205-ownT".into() }).await.unwrap_err();
        assert_eq!((r.status, r.code), (axum::http::StatusCode::CONFLICT, "task-not-mid-rebase"), "{}", r.message);
        assert!(r.message.contains("no worktree of task 261205-ownT is mid-rebase; a rebase is finished here and never started (app is not mid-rebase)"), "{}", r.message);
        let all = lines(&f, &f.nightwatch).await;
        assert_eq!(all.len(), 2, "{all:?}");
        assert_eq!(all[0], first_line);
        assert!(all[1].starts_with(&format!("nightwatch continued the rebase of 261205-ownT: app ran to its end (HEAD {} on top of {}), ", short(&head), short(&tip))) && ends_with_clock(&all[1]), "{}", all[1]);
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn resolve_rebase_is_refused_by_name_and_nothing_is_run() {
        let f = bot_fixture("session-tools-bot-resolve-rebase-refusals");
        let (own, _, _) = mid_rebase(&f, "261205-ownT", false);
        let (other, _, _) = mid_rebase(&f, "261205-othR", true);
        let (persons, _, _) = mid_rebase(&f, "261205-pErS", true);
        let (not_staged, _, _) = mid_rebase(&f, "261205-clnT", true);
        std::fs::write(not_staged.join("task-only"), "edited, not staged\n").unwrap();
        let (elsewhere, _, elsewhere_from) = mid_rebase_as(&f, "261205-blkT", true, Some("elsewhere"));
        let quiet = task_worktree_of(&f, "261205-stpT");
        let before = |wt: &Path| git_at(wt, &["rev-parse", "HEAD"]);
        let heads = [before(&own), before(&other), before(&persons), before(&not_staged), before(&elsewhere)];
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        let forbidden = axum::http::StatusCode::FORBIDDEN;
        let conflict = axum::http::StatusCode::CONFLICT;
        let go = |task: &str| BotActionArgs::ResolveRebase { task: task.into() };
        refused_fault(ctx.run(&go("261205-othR")).await.unwrap_err(), forbidden, "task-owned-by-another-bot", &["resolve_rebase refused", "the owner is watcher; a bot acts only on its own tasks"]);
        refused_fault(ctx.run(&go("261205-pErS")).await.unwrap_err(), forbidden, "task-owned-by-nobody", &["resolve_rebase refused", "the owner is nobody; a bot acts only on its own tasks"]);
        refused_fault(ctx.run(&go("261205-othP")).await.unwrap_err(), forbidden, "task-in-another-project", &["resolve_rebase refused"]);
        refused_fault(ctx.run(&go("261205-cloB")).await.unwrap_err(), conflict, "task-closed", &["261205-cloB is already closed (canceled)"]);
        refused_fault_because(ctx.run(&go("261205-mErG")).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["resolve_rebase refused: merge ticket 261205-mErG names no bot branch; a person finishes its rebase"], "a ticket that says no branch is no bot's, whoever owns its row");
        f.store.set_worktrees("261205-mErG", &[json!({"repo": "app", "branch": "main", "base_commit": "b", "commit": null, "merge_source": "bot/nightwatch"})]).unwrap();
        refused_fault_because(ctx.run(&go("261205-mErG")).await.unwrap_err(), conflict, "task-not-mid-rebase", &["no worktree of task 261205-mErG is mid-rebase"], "the bot's own branch's ticket, not mid-rebase: a rebase is finished here and never started");
        refused_fault(ctx.run(&go("261205-stpT")).await.unwrap_err(), conflict, "task-not-mid-rebase", &["resolve_rebase refused: no worktree of task 261205-stpT is mid-rebase; a rebase is finished here and never started (app is not mid-rebase)"]);
        refused_fault(ctx.run(&go("261205-runT")).await.unwrap_err(), conflict, "task-not-mid-rebase", &["no worktree of task 261205-runT is mid-rebase", "cannot be read"]);
        refused_fault(ctx.run(&go("261205-blkT")).await.unwrap_err(), forbidden, "rebase-on-another-branch", &["resolve_rebase refused: the rebase under way in the worktree of task 261205-blkT for repository app moves elsewhere, which is not the branch this task lands on there (bot/nightwatch); a bot never touches another branch"]);
        refused_fault(ctx.run(&go("261205-ownT")).await.unwrap_err(), conflict, "rebase-paths-left", &["resolve_rebase refused: a rebase of task 261205-ownT is under way with paths left; resolve them, stage them yourself with `git add` and call it again (app: unmerged paths left: f)"]);
        refused_fault(ctx.run(&go("261205-clnT")).await.unwrap_err(), conflict, "rebase-paths-left", &["app: changes not staged: task-only"]);
        refused_fault(ctx.run(&go("261205-nOnE")).await.unwrap_err(), axum::http::StatusCode::NOT_FOUND, "task-not-found", &["261205-nOnE"]);
        let chat = action_ctx(&f, &f.person, RoundStarter::Person, LandDouble::made());
        refused_fault(chat.run(&go("261205-ownT")).await.unwrap_err(), forbidden, "bot-action-not-a-bot", &["261205-p3rs is not a bot session"]);

        for (wt, head) in [&own, &other, &persons, &not_staged, &elsewhere].iter().zip(heads) {
            assert!(crate::activities::rebase::in_progress(wt).unwrap(), "{}: the rebase is still under way", wt.display());
            assert_eq!(before(wt), head, "{}: HEAD did not move", wt.display());
        }
        assert_eq!(git_at(&own, &["diff", "--name-only", "--diff-filter=U"]).trim(), "f", "still unmerged");
        assert_eq!(git_at(&elsewhere, &["rev-parse", "refs/heads/elsewhere"]), elsewhere_from, "the other branch did not move");
        assert!(!crate::activities::rebase::in_progress(&quiet).unwrap());
        assert!(lines(&f, &f.nightwatch).await.is_empty() && lines(&f, &f.person).await.is_empty(), "a refusal records nothing");
        assert!(ctx.events.after(0).is_empty(), "a refusal feeds no event");
        for (id, owner) in [("261205-ownT", Some("nightwatch")), ("261205-othR", Some("watcher")), ("261205-pErS", None), ("261205-clnT", Some("nightwatch"))] {
            assert_eq!(f.store.task(id).unwrap().unwrap().owner.as_deref(), owner, "{id}");
        }
        assert!(f.store.activities_of("261205-ownT").unwrap().is_empty());

        let tools = bot_action_tools(action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made()));
        let e = call_async(&tools[0], json!({"action": "resolve_rebase", "task": "261205-othR"})).await.unwrap_err().to_string();
        assert!(e.contains("task-owned-by-another-bot: resolve_rebase refused: task 261205-othR is owned by bot watcher: the owner is watcher; a bot acts only on its own tasks"), "{e}");
        let e = call_async(&tools[0], json!({"action": "resolve_rebase", "task": "261205-ownT"})).await.unwrap_err().to_string();
        assert!(e.contains("rebase-paths-left: resolve_rebase refused: a rebase of task 261205-ownT is under way with paths left; resolve them, stage them yourself with `git add` and call it again (app: unmerged paths left: f)"), "{e}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn every_stopped_rebase_text_tells_the_bot_to_stage_what_it_resolved() {
        let f = bot_fixture("session-tools-stopped-rebase-texts");
        let (worktree, _tip, _approved) = mid_rebase_twice(&f, "261205-ownT");
        let ctx = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
        let go = || BotActionArgs::ResolveRebase { task: "261205-ownT".into() };
        let again = ctx.run(&go()).await.unwrap();
        assert_eq!(again["outcome"], "conflict", "the rebase went on from the first file, staged, and stopped at the second: {again}");
        let (ticket, _tip, _approved) = mid_rebase_as(&f, "261205-mrG2", false, Some("bot/nightwatch"));
        let (stopped, moved) = crate::activities::rebase::merge_sync(&ticket, "main", "bot/nightwatch", None, None, "261205-mrG2").unwrap();
        assert_eq!((stopped.outcome.as_str(), moved, stopped.conflicts.len()), ("conflict", false, 1), "the ticket's rebase is left where it stopped: {stopped:?}");
        let description = BOT_ACTION_DESCRIPTION.lines().find(|l| l.starts_with("resolve_rebase {task}:")).expect("the resolve_rebase description").to_owned();
        let left = crate::activities::rebase::finish(&worktree).unwrap_err().to_string();
        let refusal = ctx.run(&go()).await.unwrap_err().message;
        let texts = [
            ("a rebase that stopped at a conflict", stopped.reason.unwrap_or_default()),
            ("finish, with paths left", left),
            ("a rebase that stopped again at a conflict", again["worktrees"][0]["reason"].as_str().unwrap_or_default().to_owned()),
            ("the wait at the round limit", crate::workflow::merge_rebase_wait_reason(&[], 0, &[], &[], "nightwatch")),
            ("the wait after a resolution round", crate::workflow::merge_round_after_reason("", "", "nightwatch")),
            ("the rebase-paths-left refusal", refusal),
            ("the resolve_rebase description", description),
        ];
        for (what, text) in texts {
            assert!(text.contains("stage") && text.contains("git add"), "{what} does not tell the bot to stage what it resolved itself: {text}");
            for unnamed in ["stage the resolution", "stage them, and", "resolve and stage"] {
                assert!(!text.contains(unnamed), "{what} still says staging without saying whose step it is ({unnamed}): {text}");
            }
        }
        let _ = std::fs::remove_dir_all(&f.d);
    }
