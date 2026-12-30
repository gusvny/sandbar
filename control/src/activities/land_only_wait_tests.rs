    use super::*;
    use crate::sessions::RunningTurns;

    const TASK: &str = "261205-wa1t";

    struct Fixture {
        d: PathBuf,
        main: PathBuf,
        base: String,
        store: Store,
        ctx: Ctx,
        input: LandOnlyIn,
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        crate::project::git(dir, args).unwrap()
    }

    fn fixture(tag: &str) -> Fixture {
        let d = crate::test_dir(tag);
        let main = d.join("ws").join("app");
        std::fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
        git(&main, &["add", "-A"]);
        git(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
        let base = git(&main, &["rev-parse", "HEAD"]);
        std::fs::write(main.join("calc.py"), "def add(a, b):\n    return a + b  # the session's edit\n").unwrap();
        std::fs::write(main.join("notes.txt"), "written by the session\n").unwrap();
        let store = Store::open(&d.join("home")).unwrap();
        store.insert_task(&crate::store::TaskRow {
            id: TASK.into(), project: "demo".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
            tags: json!([]), title: "Land the session's changes".into(), desc: "Made while talking.".into(), spec_files: json!([]), model_overrides: json!({}),
            workflow: "record".into(), workflow_id: Some("wf".into()),
            worktrees: json!([{"repo": "app", "branch": "main", "base_commit": base, "commit": null}]),
            rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.join("home") };
        let input = LandOnlyIn {
            task: TASK.into(), project: "demo".into(),
            repo: RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: base.clone(), worktree: main.to_string_lossy().into_owned() },
            title: "Land the session's changes".into(), desc: "Made while talking.".into(),
            run_dir: d.join("ws/.sandbar/runs").join(TASK).join("run").to_string_lossy().into_owned(),
        };
        Fixture { d, main, base, store, ctx, input }
    }

    fn pacing(limit_ms: u64) -> land_only::WaitPacing {
        land_only::WaitPacing { poll: Duration::from_millis(5), limit: Duration::from_millis(limit_ms) }
    }

    async fn waiting_row(f: &Fixture) -> Option<crate::store::ActivityRow> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Some(last) = f.store.activities_of(TASK).unwrap().pop() {
                if last.status.is_none() && last.reason.as_deref().is_some_and(|r| r.starts_with("waiting for the running turn to end")) {
                    return Some(last);
                }
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        None
    }

    fn spawn_step(f: &Fixture, running: &RunningTurns, pacing: land_only::WaitPacing, cancelled: impl Future<Output = ()> + Send + 'static) -> tokio::task::JoinHandle<Result<LandOnlyOut, ActivityError>> {
        let clock = LandAttemptClock::start(&f.store, TASK, Some(1)).unwrap();
        let (c, input, running) = (f.ctx.clone(), f.input.clone(), running.clone());
        tokio::spawn(async move { land_only_step(&c, &clock, &input, &running, pacing, cancelled, |_| std::future::ready(())).await })
    }

    async fn a_turn_runs(running: &RunningTurns) {
        running.claim("261205-abcd", "demo").await.expect("precondition: the session is free");
        assert_eq!(running.busy_of("demo").await, vec!["261205-abcd".to_owned()]);
    }

    #[tokio::test]
    async fn the_land_step_waits_for_the_running_turn_and_commits_the_tree_as_it_is_when_it_ends() {
        let f = fixture("land-only-waits");
        let running = RunningTurns::default();
        a_turn_runs(&running).await;
        let step = spawn_step(&f, &running, pacing(5_000), std::future::pending());
        let row = waiting_row(&f).await.expect("the step says it waits");
        let reason = row.reason.clone().unwrap();
        assert!(reason.starts_with("waiting for the running turn to end ("), "{reason}");
        assert!(reason.ends_with("): session 261205-abcd"), "{reason}");
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), f.base, "nothing is committed while the turn runs");
        assert_eq!(git(&f.main, &["status", "--porcelain"]).lines().count(), 2, "the session's changes stay as they are");
        assert!(f.ctx.events.after(0).iter().any(|e| e.change["status"] == "waiting" && e.change["reason"].as_str() == Some(reason.as_str())), "an event carries the wait too");
        std::fs::write(f.main.join("calc.py"), "def add(a, b):\n    return a + b  # edited again during the wait\n").unwrap();
        std::fs::write(f.main.join("during-the-wait.txt"), "written while the step waited\n").unwrap();
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), f.base, "still nothing");
        running.release("261205-abcd").await;
        let out = step.await.unwrap().unwrap();
        assert_eq!(out.outcome, "landed", "{}", out.reason.clone().unwrap_or_default());
        let head = git(&f.main, &["rev-parse", "HEAD"]);
        assert_eq!(out.commit.as_deref(), Some(head.as_str()));
        assert_eq!(out.base_commit, f.base);
        assert_eq!(git(&f.main, &["rev-parse", "HEAD~1"]), f.base, "one commit on top of the base");
        let files = git(&f.main, &["show", "--name-only", "--format=", "HEAD"]);
        for name in ["calc.py", "notes.txt", "during-the-wait.txt"] {
            assert!(files.lines().any(|l| l == name), "{name} is in what landed: {files}");
        }
        assert_eq!(std::fs::read_to_string(f.main.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b  # edited again during the wait\n", "the edit made during the wait is what landed");
        assert_eq!(git(&f.main, &["status", "--porcelain"]), "", "clean after");
        assert!(git(&f.main, &["log", "-1", "--format=%an <%ae>%n%B"]).starts_with("sandbar-agent <sandbar-agent@localhost>\nWhat: Land the session's changes\nWhy: Made while talking.\n"), "the same author and message as before");
        let row = f.store.activities_of(TASK).unwrap().pop().unwrap();
        assert_eq!((row.status.as_deref(), row.reason.clone()), (Some("green"), None));
        let result = row.result.unwrap();
        assert!(result.get("waited_for_turn_s").and_then(Value::as_f64).is_some_and(|s| s >= 0.0), "{result}");
        assert_eq!(result["commit"], head.as_str());
        assert_eq!(f.store.task(TASK).unwrap().unwrap().worktrees[0]["commit"], head.as_str(), "the task's worktree entry has the commit");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn the_step_hands_what_it_waits_for_to_the_activity_s_progress_at_every_poll() {
        let f = fixture("land-only-progress");
        let running = RunningTurns::default();
        a_turn_runs(&running).await;
        let clock = LandAttemptClock::start(&f.store, TASK, Some(1)).unwrap();
        let reported = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (c, input, turns, sink) = (f.ctx.clone(), f.input.clone(), running.clone(), reported.clone());
        let step = tokio::spawn(async move {
            land_only_step(&c, &clock, &input, &turns, pacing(5_000), std::future::pending(), move |w| {
                sink.lock().unwrap().push(w.clone());
                async {}
            })
            .await
        });
        let row = waiting_row(&f).await.expect("it waits");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while reported.lock().unwrap().len() < 3 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let said = reported.lock().unwrap().clone();
        assert!(said.len() >= 3, "one report per poll: {said:?}");
        assert!(said.iter().all(|w| w.busy == vec!["261205-abcd"] && w.words().starts_with("waiting for the running turn to end (") && w.words().ends_with("): session 261205-abcd")), "each report is the wait's words: {said:?}");
        assert!(said.windows(2).all(|p| p[0].waited <= p[1].waited), "how long it has waited only grows: {said:?}");
        assert!(said.iter().any(|w| w.words() == row.reason.clone().unwrap()), "the row's words are one of the reports: {} vs {said:?}", row.reason.unwrap());
        let waiting_events = f.ctx.events.after(0).iter().filter(|e| e.change["status"] == "waiting").count();
        assert!(waiting_events >= said.len() - 1, "an event per poll too: {waiting_events} events for {} reports", said.len());
        running.release("261205-abcd").await;
        assert_eq!(step.await.unwrap().unwrap().outcome, "landed");
        let after = reported.lock().unwrap().clone();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(reported.lock().unwrap().len(), after.len(), "nothing more is reported once the turn ended");
        assert!(after.last().unwrap().waited < Duration::from_secs(5), "the reports stopped with the turn, not with the bound");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_wait_that_reaches_its_bound_skips_the_repository_naming_who_is_still_busy_and_the_task_closes_canceled() {
        let f = fixture("land-only-bound");
        let running = RunningTurns::default();
        a_turn_runs(&running).await;
        let out = spawn_step(&f, &running, pacing(40), std::future::pending()).await.unwrap().unwrap();
        assert_eq!(out.outcome, "skipped");
        let reason = out.reason.clone().unwrap();
        assert!(reason.starts_with("session-busy: waited "), "{reason}");
        assert!(reason.ends_with(" for the running turn to end; session 261205-abcd still busy; nothing was committed"), "{reason}");
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), f.base, "nothing was committed");
        assert_eq!(git(&f.main, &["status", "--porcelain"]).lines().count(), 2, "the session's changes stay uncommitted, as they were");
        let row = f.store.activities_of(TASK).unwrap().pop().unwrap();
        assert_eq!((row.status.as_deref(), row.reason.as_deref()), (Some("skipped"), Some(reason.as_str())));
        assert!(row.result.unwrap()["waited_for_turn_s"].as_f64().is_some_and(|s| s < 1.0), "a wait of milliseconds");
        assert!(f.ctx.events.after(0).iter().any(|e| e.change["status"] == "waiting"), "the wait was reported while it lasted");
        let (state, why) = land_only::close_decision(&[], &[("app".into(), reason.clone())]);
        assert_eq!(state, "canceled");
        let why = why.unwrap();
        assert!(why.starts_with("nothing to land (app: session-busy: waited ") && why.ends_with("; nothing was committed)"), "{why}");
        running.release("261205-abcd").await;
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_step_cancelled_while_it_waits_commits_nothing_and_says_so_on_its_row() {
        let f = fixture("land-only-cancel");
        let running = RunningTurns::default();
        a_turn_runs(&running).await;
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let step = spawn_step(&f, &running, pacing(5_000), async move {
            let _ = rx.await;
        });
        waiting_row(&f).await.expect("it waits before the cancel");
        tx.send(()).unwrap();
        let err = step.await.unwrap().unwrap_err();
        assert!(matches!(err, ActivityError::Cancelled { details: Some(_) }), "the step answers a cancel as cancelled, with its reason as the details, never as a failure Temporal could retry: {err:?}");
        let row = f.store.activities_of(TASK).unwrap().pop().unwrap();
        assert_eq!(row.status.as_deref(), Some("error"));
        let reason = row.reason.clone().unwrap();
        assert!(reason.starts_with("cancelled while waiting for the running turn to end ("), "{reason}");
        assert!(reason.ends_with("): session 261205-abcd; nothing was committed"), "{reason}");
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), f.base, "nothing was committed");
        running.release("261205-abcd").await;
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn the_stale_refresh_and_the_secret_scan_still_refuse_after_the_wait() {
        let f = fixture("land-only-stale-after-wait");
        git(&f.main, &["checkout", "-q", "--", "calc.py"]);
        std::fs::remove_file(f.main.join("notes.txt")).unwrap();
        std::fs::write(f.main.join("calc.py"), "def add(a, b):\n    return a + b  # landed elsewhere\n").unwrap();
        git(&f.main, &["add", "-A"]);
        git(&f.main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "landed elsewhere"]);
        let landed = git(&f.main, &["rev-parse", "HEAD"]);
        git(&f.main, &["read-tree", "-u", "--reset", &f.base]);
        assert!(git(&f.main, &["status", "--porcelain"]).starts_with("M  calc.py"), "precondition: the stale shape");
        let running = RunningTurns::default();
        a_turn_runs(&running).await;
        let step = spawn_step(&f, &running, pacing(5_000), std::future::pending());
        waiting_row(&f).await.expect("it waits for the turn");
        running.release("261205-abcd").await;
        let out = step.await.unwrap().unwrap();
        assert_eq!(out.outcome, "skipped");
        assert_eq!(out.reason.as_deref(), Some("checkout refreshed to HEAD; nothing to land"));
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), landed, "HEAD is unchanged");
        assert_eq!(git(&f.main, &["status", "--porcelain"]), "", "the checkout is clean after the repair");
        let row = f.store.activities_of(TASK).unwrap().pop().unwrap();
        assert_eq!(row.status.as_deref(), Some("skipped"));
        let (state, _) = land_only::close_decision(&[], &[("app".into(), out.reason.unwrap())]);
        assert_eq!(state, "canceled", "a refreshed checkout has nothing to land");
        let _ = std::fs::remove_dir_all(&f.d);

        let f = fixture("land-only-secret-after-wait");
        std::fs::write(f.main.join("notes.txt"), format!("token = sk-{}\n", "a".repeat(24))).unwrap();
        let running = RunningTurns::default();
        a_turn_runs(&running).await;
        let step = spawn_step(&f, &running, pacing(5_000), std::future::pending());
        waiting_row(&f).await.expect("it waits for the turn");
        running.release("261205-abcd").await;
        let out = step.await.unwrap().unwrap();
        assert_eq!(out.outcome, "skipped");
        let reason = out.reason.unwrap();
        assert!(reason.starts_with("key-like string in file(s) that would be committed: notes.txt (openai-like key)"), "{reason}");
        assert!(!reason.contains("sk-aaaa"), "the string itself is never the reason: {reason}");
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), f.base, "nothing was committed");
        assert!(git(&f.main, &["diff", "--cached", "--name-only"]).is_empty(), "nothing was staged");
        assert_eq!(f.store.activities_of(TASK).unwrap().pop().unwrap().status.as_deref(), Some("skipped"));
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn the_wait_says_who_and_how_long_and_ends_quiet_busy_or_cancelled() {
        assert_eq!((land_only::TURN_POLL_S, land_only::TURN_WAIT_LIMIT_S), (5, 600), "every five seconds, up to ten minutes");
        assert_eq!(land_only::TURN_WAIT, land_only::WaitPacing { poll: Duration::from_secs(5), limit: Duration::from_secs(600) });
        let one = land_only::TurnWait { busy: vec!["261205-abcd".into()], waited: Duration::from_secs(80) };
        assert_eq!(one.words(), "waiting for the running turn to end (1 m 20 s): session 261205-abcd");
        assert_eq!(land_only::TurnWait { busy: vec!["261205-abcd".into(), "261205-efgh".into()], waited: Duration::from_secs(5) }.words(), "waiting for the running turn to end (5 s): session 261205-abcd, 261205-efgh");
        let bound = land_only::TurnWait { busy: one.busy.clone(), waited: Duration::from_secs(600) };
        assert_eq!(bound.gave_up(), "session-busy: waited 10 m 0 s for the running turn to end; session 261205-abcd still busy; nothing was committed");
        assert!(land_only::TurnWait { busy: vec!["a".into(), "b".into()], waited: Duration::from_secs(600) }.gave_up().contains("sessions a, b still busy"));
        for (secs, words) in [(0, "0 s"), (45, "45 s"), (80, "1 m 20 s"), (600, "10 m 0 s"), (3720, "1 h 2 m")] {
            assert_eq!(land_only::clock(Duration::from_secs(secs)), words);
        }

        let running = RunningTurns::default();
        let mut said = Vec::new();
        let end = land_only::wait_for_quiet(&running, "demo", land_only::TURN_WAIT, std::future::pending(), |w| {
            said.push(w.clone());
            async {}
        }).await;
        let land_only::WaitEnd::Quiet(waited) = end else { panic!("a quiet project is not waited for: {end:?}") };
        assert!(waited < Duration::from_millis(5), "no poll passed before it saw the project quiet: {waited:?}");
        assert!(said.is_empty(), "a quiet project is not waited for");
        a_turn_runs(&running).await;
        let releaser = { let running = running.clone(); tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(25)).await; running.release("261205-abcd").await; }) };
        let end = land_only::wait_for_quiet(&running, "demo", pacing(5_000), std::future::pending(), |w| {
            said.push(w.clone());
            async {}
        }).await;
        releaser.await.unwrap();
        let land_only::WaitEnd::Quiet(waited) = end else { panic!("the turn ended: {end:?}") };
        assert!(!waited.is_zero(), "it waited for the turn");
        assert!(said.iter().all(|w| w.busy == vec!["261205-abcd"]), "each look names the session: {said:?}");
        a_turn_runs(&running).await;
        let end = land_only::wait_for_quiet(&running, "demo", pacing(30), std::future::pending(), |_| async {}).await;
        let land_only::WaitEnd::StillBusy(w) = end else { panic!("the bound: {end:?}") };
        assert_eq!(w.busy, vec!["261205-abcd"]);
        assert!(w.waited >= Duration::from_millis(30));
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(10)).await; let _ = tx.send(()); });
        let end = land_only::wait_for_quiet(&running, "demo", pacing(5_000), async move { let _ = rx.await; }, |_| async {}).await;
        let land_only::WaitEnd::Cancelled(w) = end else { panic!("cancelled: {end:?}") };
        assert_eq!(w.busy, vec!["261205-abcd"]);
        running.release("261205-abcd").await;
    }

    fn declare_project(f: &Fixture, app_branch: &str) {
        let ws = f.d.join("ws");
        let knowledge = ws.join("knowledge");
        std::fs::create_dir_all(&knowledge).unwrap();
        git(&knowledge, &["init", "-q", "-b", "main"]);
        std::fs::write(
            knowledge.join("sandbar.project"),
            format!("version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"{app_branch}\"\nmode = \"fast-forward\"\n[[repositories]]\nid = \"knowledge\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.record]\ndefinition = \"builtin.land-only\"\n[roles.developer]\nagent = \"pi\"\nmodel = \"m\"\npermission = \"workspace-write\"\n"),
        )
        .unwrap();
        git(&knowledge, &["add", "sandbar.project"]);
        git(&knowledge, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "the declaration"]);
        std::os::unix::fs::symlink("knowledge/sandbar.project", ws.join("sandbar.project")).unwrap();
        f.store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
    }

    fn lands_on_the_bot_branch(f: &mut Fixture) {
        f.store.set_worktrees(TASK, &[json!({"repo": "app", "branch": "bot/nightwatch", "base_commit": f.base, "commit": null})]).unwrap();
        f.input.repo.branch = "bot/nightwatch".into();
    }

    fn bot_fixture(tag: &str) -> Fixture {
        let mut f = fixture(tag);
        declare_project(&f, "main");
        lands_on_the_bot_branch(&mut f);
        f.store.assign_owner(TASK, Some("nightwatch"), &json!({"line": "opened by nightwatch"})).unwrap();
        f
    }

    fn person_on_the_bot_branch_fixture(tag: &str) -> Fixture {
        let mut f = fixture(tag);
        git(&f.main, &["checkout", "-q", "-b", "bot/nightwatch"]);
        declare_project(&f, "bot/nightwatch");
        lands_on_the_bot_branch(&mut f);
        f
    }

    #[tokio::test]
    async fn a_bot_s_land_only_task_commits_the_main_checkout_onto_its_branch_and_main_stays_where_it_was() {
        let f = bot_fixture("land-only-bot-lands");
        let running = RunningTurns::default();
        let out = spawn_step(&f, &running, pacing(5_000), std::future::pending()).await.unwrap().unwrap();
        assert_eq!(out.outcome, "landed", "{}", out.reason.clone().unwrap_or_default());
        let commit = out.commit.clone().expect("the landed commit");
        assert_eq!(git(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), commit, "the commit is on the bot's branch");
        assert_eq!(git(&f.main, &["rev-parse", "bot/nightwatch~1"]), f.base, "built on the declared branch's tip, where the branch starts");
        assert_eq!(out.base_commit, f.base, "the base is the tip the commit was built on");
        assert_eq!(git(&f.main, &["rev-parse", "refs/heads/main"]), f.base, "the declared branch does not move");
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), f.base, "the checkout's HEAD does not move");
        assert_eq!(git(&f.main, &["symbolic-ref", "--short", "HEAD"]), "main", "the checkout stays on its branch");
        assert_eq!(git(&f.main, &["status", "--porcelain"]), "", "the checkout is clean: the edit now lives on bot/nightwatch only");
        assert!(!f.main.join("notes.txt").exists(), "the file the session added left the working tree");
        assert_eq!(std::fs::read_to_string(f.main.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b\n", "the edit left the working tree");
        let files = git(&f.main, &["show", "--name-only", "--format=", &commit]);
        assert_eq!(files, "calc.py\nnotes.txt", "everything the session left is in the commit: {files}");
        assert!(git(&f.main, &["log", "-1", "--format=%an <%ae>%n%B", &commit]).starts_with("sandbar-agent <sandbar-agent@localhost>\nWhat: Land the session's changes\nWhy: Made while talking.\n"), "the land-only body as a person's landing writes it");
        let row = f.store.activities_of(TASK).unwrap().pop().unwrap();
        assert_eq!((row.status.as_deref(), row.reason.clone()), (Some("green"), None));
        let result = row.result.unwrap();
        assert_eq!((result["branch"].as_str(), result["commit"].as_str(), result["workflow"].as_str()), (Some("bot/nightwatch"), Some(commit.as_str()), Some("land-only")), "{result}");
        let worktree = &f.store.task(TASK).unwrap().unwrap().worktrees[0];
        assert_eq!((worktree["branch"].as_str(), worktree["commit"].as_str(), worktree["base_commit"].as_str()), (Some("bot/nightwatch"), Some(commit.as_str()), Some(f.base.as_str())), "the task's worktree entry carries the landed commit: {worktree}");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_s_land_only_task_whose_changes_conflict_with_its_branch_skips_and_nothing_moves() {
        let f = bot_fixture("land-only-bot-conflict");
        git(&f.main, &["checkout", "-q", "-b", "bot/nightwatch"]);
        let edit = std::fs::read_to_string(f.main.join("calc.py")).unwrap();
        std::fs::write(f.main.join("calc.py"), "def add(a, b):\n    return b + a  # the branch's own change\n").unwrap();
        git(&f.main, &["add", "calc.py"]);
        git(&f.main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "the branch's own change"]);
        let bot_tip = git(&f.main, &["rev-parse", "HEAD"]);
        git(&f.main, &["checkout", "-q", "main"]);
        std::fs::write(f.main.join("calc.py"), edit).unwrap();
        let out = spawn_step(&f, &RunningTurns::default(), pacing(5_000), std::future::pending()).await.unwrap().unwrap();
        assert_eq!(out.outcome, "skipped");
        assert!(out.commit.is_none());
        let reason = out.reason.unwrap();
        assert!(reason.starts_with("the checkout's changes do not apply cleanly onto bot/nightwatch (its tip ") && reason.ends_with("nothing was committed"), "{reason}");
        assert_eq!(git(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), bot_tip, "the bot branch does not move");
        assert_eq!(git(&f.main, &["rev-parse", "refs/heads/main"]), f.base);
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), f.base);
        assert_eq!(git(&f.main, &["status", "--porcelain"]).lines().count(), 2, "the session's changes stay as they are");
        let row = f.store.activities_of(TASK).unwrap().pop().unwrap();
        assert_eq!(row.status.as_deref(), Some("skipped"));
        assert_eq!(row.reason.as_deref(), Some(reason.as_str()));
        assert!(f.store.task(TASK).unwrap().unwrap().worktrees[0]["commit"].is_null(), "no commit is recorded");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_s_land_only_task_reads_only_a_checkout_on_the_declared_branch() {
        let f = bot_fixture("land-only-bot-other-branch");
        git(&f.main, &["checkout", "-q", "-b", "dev"]);
        let out = spawn_step(&f, &RunningTurns::default(), pacing(5_000), std::future::pending()).await.unwrap().unwrap();
        assert_eq!(out.outcome, "skipped");
        let reason = out.reason.unwrap();
        assert!(reason.contains(r#"on branch "dev""#) && reason.contains(r#"branch "main""#), "the branch named is the declared one: {reason}");
        assert!(crate::project::git(&f.main, &["rev-parse", "--verify", "--quiet", "refs/heads/bot/nightwatch"]).is_err(), "nothing is made on the bot's branch");
        assert_eq!(git(&f.main, &["status", "--porcelain"]).lines().count(), 2, "the changes stay uncommitted");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_bot_s_land_only_task_on_a_repository_the_project_no_longer_declares_skips_by_name() {
        let mut f = bot_fixture("land-only-bot-undeclared");
        f.input.repo.id = "lib".into();
        let out = spawn_step(&f, &RunningTurns::default(), pacing(5_000), std::future::pending()).await.unwrap().unwrap();
        assert_eq!(out.outcome, "skipped");
        let reason = out.reason.unwrap();
        assert!(reason.starts_with("repository \"lib\" is no longer declared by project \"demo\""), "{reason}");
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), f.base, "nothing is committed");
        let row = f.store.activities_of(TASK).unwrap().pop().unwrap();
        assert_eq!((row.status.as_deref(), row.result.as_ref().and_then(|r| r["repo"].as_str())), (Some("skipped"), Some("lib")), "the row names the repository it gave up on: {:?}", row.result);
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_person_s_land_only_task_on_a_project_that_declares_a_bot_branch_lands_in_place_and_the_next_landing_does_not_revert_it() {
        let f = person_on_the_bot_branch_fixture("land-only-person-on-bot-branch");
        assert_eq!(git(&f.main, &["symbolic-ref", "--short", "HEAD"]), "bot/nightwatch", "precondition: the checkout sits on the declared branch, which is called bot/nightwatch");
        let out = spawn_step(&f, &RunningTurns::default(), pacing(5_000), std::future::pending()).await.unwrap().unwrap();
        assert_eq!(out.outcome, "landed", "{}", out.reason.clone().unwrap_or_default());
        let first = out.commit.clone().expect("the landed commit");
        assert_eq!((out.base_commit.as_str(), out.reason.as_ref()), (f.base.as_str(), None));
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), first, "the person's landing moves the checkout's HEAD, as it always did");
        assert_eq!(git(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), first, "onto the declared branch");
        assert_eq!(git(&f.main, &["rev-parse", "HEAD~1"]), f.base, "on top of the checkout's tip");
        assert_eq!(git(&f.main, &["symbolic-ref", "--short", "HEAD"]), "bot/nightwatch");
        assert_eq!(git(&f.main, &["status", "--porcelain"]), "", "the checkout is clean: the added file is tracked on the branch and stays on disk");
        assert!(f.main.join("notes.txt").is_file(), "the added file stays in the working tree");
        assert_eq!(git(&f.main, &["ls-files"]), "calc.py\nnotes.txt", "both files are tracked on the declared branch");
        assert_eq!(std::fs::read_to_string(f.main.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b  # the session's edit\n");
        let worktree = &f.store.task(TASK).unwrap().unwrap().worktrees[0];
        assert_eq!((worktree["branch"].as_str(), worktree["commit"].as_str(), worktree["base_commit"].as_str()), (Some("bot/nightwatch"), Some(first.as_str()), Some(f.base.as_str())), "the task's worktree entry carries the landed commit: {worktree}");
        let row = f.store.activities_of(TASK).unwrap().pop().unwrap();
        assert_eq!((row.status.as_deref(), row.reason.clone()), (Some("green"), None));
        assert_eq!(row.result.unwrap()["branch"], "bot/nightwatch");

        std::fs::write(f.main.join("calc.py"), "def add(a, b):\n    return a + b  # a second hand edit\n").unwrap();
        let out = spawn_step(&f, &RunningTurns::default(), pacing(5_000), std::future::pending()).await.unwrap().unwrap();
        assert_eq!(out.outcome, "landed", "{}", out.reason.clone().unwrap_or_default());
        let second = out.commit.unwrap();
        assert_eq!(git(&f.main, &["show", "--name-status", "--format=", &second]), "M\tcalc.py", "the second landing commits the second edit alone, not the first landing's file as a deletion");
        assert_eq!(git(&f.main, &["ls-files"]), "calc.py\nnotes.txt", "the first landing's file is still on the branch");
        assert!(f.main.join("notes.txt").is_file());
        assert_eq!(git(&f.main, &["status", "--porcelain"]), "");
        let _ = std::fs::remove_dir_all(&f.d);
    }

    #[tokio::test]
    async fn a_land_only_task_whose_landing_branch_is_not_the_checkout_s_lands_there_whatever_its_owner_is_now() {
        let f = bot_fixture("land-only-given-back");
        f.store.assign_owner(TASK, None, &json!({"line": "nightwatch gave the task back"})).unwrap();
        assert!(f.store.task(TASK).unwrap().unwrap().owner.is_none(), "precondition: a person owns the task now");
        let out = spawn_step(&f, &RunningTurns::default(), pacing(5_000), std::future::pending()).await.unwrap().unwrap();
        assert_eq!(out.outcome, "landed", "{}", out.reason.clone().unwrap_or_default());
        assert_eq!(git(&f.main, &["rev-parse", "refs/heads/bot/nightwatch"]), out.commit.unwrap(), "the landing branch the task was opened with is where it lands");
        assert_eq!(git(&f.main, &["rev-parse", "refs/heads/main"]), f.base, "the declared branch does not move");
        assert_eq!(git(&f.main, &["rev-parse", "HEAD"]), f.base, "nor the checkout's HEAD");
        assert_eq!(git(&f.main, &["status", "--porcelain"]), "");
        assert!(!f.main.join("notes.txt").exists(), "the added file left the working tree: it lives on bot/nightwatch");
        let _ = std::fs::remove_dir_all(&f.d);
    }
