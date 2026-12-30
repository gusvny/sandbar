    #[test]
    fn the_profile_for_each_permission_is_a_pure_text_policy() {
        let root = Path::new("/work/project");
        let state = Path::new("/work/state");
        let ro = sandbox_profile("read-only", root, state).unwrap();
        assert!(ro.contains("(deny default)"), "{ro}");
        assert!(!ro.contains("file-write"), "read-only denies every write:\n{ro}");
        assert!(ro.contains("(allow file-read*)"), "{ro}");

        for permission in ["workspace-write", "extended"] {
            let p = sandbox_profile(permission, root, state).unwrap();
            assert!(p.contains("(deny default)"), "{p}");
            assert!(p.contains("(allow file-write*"), "{p}");
            assert!(p.contains("(subpath \"/work/project\")"), "{p}");
            assert!(p.contains("(subpath \"/work/state\")"), "{p}");
            assert!(p.contains("(literal \"/dev/null\")"), "{p}");
            assert!(!p.contains("/dev/zero") && !p.contains("/dev/tty"), "only /dev/null is writable as a device:\n{p}");
            assert!(!p.contains("(subpath \"/Users"), "writes outside the root and state stay denied:\n{p}");
            assert_eq!(p, sandbox_profile(permission, root, state).unwrap(), "the profile is a pure function");
        }
        assert_eq!(
            sandbox_profile("workspace-write", root, state).unwrap(),
            sandbox_profile("extended", root, state).unwrap(),
            "extended has the same tool set and policy"
        );
        assert!(sandbox_profile("root", root, state).unwrap_err().contains("root"));
    }

    #[test]
    fn the_sandbox_environment_passes_the_toolchain_and_keeps_scratch_inside_the_session() {
        let state = Path::new("/work/sessions/251201-abcd/state");
        let serve = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect::<HashMap<_, _>>();
        let serve_env = serve(&[
            ("HOME", "/Users/person"),
            ("PATH", "/Users/person/.cargo/bin:/usr/bin:/bin"),
            ("RUSTUP_HOME", "/Users/person/.rustup"),
            ("CARGO_HOME", "/Users/person/.cargo"),
            ("CARGO_TARGET_DIR", "/Users/person/cargo-target"),
            ("HTTPS_PROXY", "http://proxy.example:7897"),
            ("HTTP_PROXY", "http://proxy.example:7897"),
            ("NO_PROXY", "example.com"),
            ("LANG", "en_US.UTF-8"),
            ("LC_ALL", "en_US.UTF-8"),
            ("UNRELATED", "must not leak into a command"),
        ]);
        let env = sandbox_shell_env(&serve_env, state);
        for k in ["PATH", "RUSTUP_HOME", "CARGO_HOME", "CARGO_TARGET_DIR", "HTTPS_PROXY", "HTTP_PROXY", "LANG", "LC_ALL"] {
            assert_eq!(env.get(k), serve_env.get(k), "{k} is passed through");
        }
        assert!(env["NO_PROXY"].starts_with("example.com,"), "{}", env["NO_PROXY"]);
        assert_eq!(env["HOME"], "/work/sessions/251201-abcd/state/home", "HOME stays inside the session");
        assert_eq!(env["TMPDIR"], "/work/sessions/251201-abcd/state/tmp", "TMPDIR is the session's temporary directory");
        assert_eq!(env["XDG_CACHE_HOME"], "/work/sessions/251201-abcd/state/cache");
        assert!(!env.contains_key("UNRELATED"), "only the named variables are inherited");

        let mut unset_target = serve_env.clone();
        unset_target.remove("CARGO_TARGET_DIR");
        assert!(!sandbox_shell_env(&unset_target, state).contains_key("CARGO_TARGET_DIR"), "an unset optional variable stays unset");
    }

    #[test]
    fn the_review_environment_disables_git_optional_locks_in_the_read_only_worktree() {
        let state = Path::new("/work/runs/t1/run/state/review-1");
        let env = review_shell_env(&HashMap::new(), state);
        assert_eq!(env.get("GIT_OPTIONAL_LOCKS").map(String::as_str), Some("0"));
        assert_eq!(env["TMPDIR"], "/work/runs/t1/run/state/review-1/tmp");
        assert_eq!(env["HOME"], "/work/runs/t1/run/state/review-1/home");
    }

    #[test]
    fn rustup_defaults_are_taken_from_the_serve_home_never_hard_coded() {
        let state = Path::new("/work/state");
        let serve_env = [("HOME", "/Users/person"), ("PATH", "/Users/person/.cargo/bin:/usr/bin")]
            .iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect::<HashMap<_, _>>();
        let env = sandbox_shell_env(&serve_env, state);
        assert_eq!(env["RUSTUP_HOME"], "/Users/person/.rustup");
        assert_eq!(env["CARGO_HOME"], "/Users/person/.cargo");
        assert_eq!(env["HOME"], "/work/state/home");
    }

    #[test]
    fn a_sandbox_turn_creates_and_cleans_its_temporary_directory() {
        if !sandbox_exec_available() {
            eprintln!("sandbox-exec is unavailable on this host; skipping the temporary directory test");
            return;
        }
        let data = test_dir("sessions-sandbox-tmp");
        let root = data.join("root");
        std::fs::create_dir_all(&root).unwrap();
        let runtime = prepare_sandbox(&data, "251201-abcd", "workspace-write", &root).unwrap();
        let tmp = runtime.tmp_dir.clone();
        assert!(tmp.is_dir(), "the turn starts with its temporary directory");
        std::fs::write(tmp.join("scratch"), "work").unwrap();
        drop(runtime);
        assert!(!tmp.exists(), "the temporary directory is removed when the turn ends");
    }

    #[test]
    fn the_sandbox_round_trip_writes_inside_the_root_and_is_denied_outside() {
        if !sandbox_exec_available() {
            eprintln!("sandbox-exec is unavailable on this host; skipping the round-trip test");
            return;
        }
        let dir = test_dir("sessions-sandbox-roundtrip");
        let root = dir.join("root");
        let state = dir.join("state");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let profile = dir.join("policy.sb");
        std::fs::write(&profile, sandbox_profile("workspace-write", &root, &state).unwrap()).unwrap();

        let inside = std::process::Command::new(SANDBOX_EXEC)
            .args(["-f", profile.to_str().unwrap(), "/bin/bash", "-c", "printf inside > allowed.txt"])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(inside.success(), "a write under the project root succeeds");
        assert_eq!(std::fs::read_to_string(root.join("allowed.txt")).unwrap(), "inside");

        let denied_path = outside.join("denied.txt");
        let denied = std::process::Command::new(SANDBOX_EXEC)
            .args(["-f", profile.to_str().unwrap(), "/bin/bash", "-c", &format!("printf outside > {}", denied_path.display())])
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(!denied.success() || !denied_path.exists(), "a write outside the root and state is denied");
        assert!(!denied_path.exists());
    }

    #[test]
    fn a_bot_session_s_sandbox_denies_the_main_checkout_s_git_but_keeps_its_working_tree_and_a_task_worktree_writable() {
        if !sandbox_exec_available() {
            eprintln!("sandbox-exec is unavailable on this host; skipping the read-only git round-trip test");
            return;
        }
        let dir = test_dir("sessions-sandbox-readonly-git");
        let root = dir.join("root");
        let state = dir.join("state");
        let main = root.join("app");
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        let git = |cwd: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").args(["-C", cwd.to_str().unwrap()]).args(["-c", "user.name=t", "-c", "user.email=t@x", "-c", "commit.gpgsign=false"]).args(args).env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
            assert!(out.status.success(), "git {} in {} failed: {}{}", args.join(" "), cwd.display(), String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        git(&main, &["init", "-q", "-b", "main"]);
        std::fs::write(main.join("README.md"), "before\n").unwrap();
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "init"]);
        let main_tip = git(&main, &["rev-parse", "HEAD"]);
        let worktree = root.join(".sandbar/runs/261223-noXn/261223-noXn-app");
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        git(&main, &["worktree", "add", "-q", "-b", "bot/nightwatch", worktree.to_str().unwrap(), "main"]);
        let profile = dir.join("policy.sb");
        std::fs::write(&profile, sandbox_profile_for_git("workspace-write", &[root.clone()], &state, &[], &[main.join(".git")], None).unwrap()).unwrap();
        let run = |cwd: &Path, script: &str| {
            let out = std::process::Command::new(SANDBOX_EXEC)
                .args(["-f", profile.to_str().unwrap(), "/bin/bash", "-c", script])
                .current_dir(cwd)
                .env("HOME", state.join("home"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("PATH", std::env::var_os("PATH").unwrap())
                .output()
                .unwrap();
            (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).trim().to_owned())
        };
        let (ok, said) = run(&main, "printf 'a hand edit\\n' > README.md");
        assert!(ok, "the working tree of the main checkout stays writable: {said}");
        let (ok, said) = run(&main, "git add -A");
        assert!(!ok, "git add in the main checkout fails: the index is read-only: {said}");
        assert!(!main.join(".git/index.lock").exists(), "no lock file is left behind");
        let (ok, said) = run(&main, "git commit -qm 'from the shell'");
        assert!(!ok && said.contains("Operation not permitted"), "a commit on the main checkout fails read-only: {said}");
        let (ok, said) = run(&main, &format!("git update-ref refs/heads/main {}", main_tip));
        assert!(!ok, "the declared branch cannot be moved from the main checkout: {said}");
        let (ok, said) = run(&worktree, "printf 'in the worktree\\n' > edit.md && git add -A && git commit -qm 'a task round' && git rev-parse HEAD");
        assert!(ok, "a bot still commits in a worktree of its own task on its branch: {said}");
        assert_eq!(git(&worktree, &["log", "-1", "--format=%s"]), "a task round", "the commit is on the worktree's branch");
        assert_ne!(git(&main, &["rev-parse", "refs/heads/bot/nightwatch"]), main_tip, "the bot's own branch moved");
        assert_eq!(git(&main, &["rev-parse", "refs/heads/main"]), main_tip, "main did not move");
        assert_eq!(git(&main, &["rev-parse", "HEAD"]), main_tip, "the main checkout's HEAD did not move");
        git(&main, &["worktree", "remove", "--force", worktree.to_str().unwrap()]);
    }

    #[test]
    fn removing_a_session_deletes_old_pi_state_and_the_sandbox_directories() {
        let data = test_dir("sessions-remove-state");
        let id = "251202-7SJI";
        std::fs::create_dir_all(session_root(&data, id).join("pi")).unwrap();
        std::fs::create_dir_all(session_state_dir(&data, id)).unwrap();
        std::fs::create_dir_all(session_control_dir(&data, id)).unwrap();
        remove_session_state(&data, id).unwrap();
        assert!(!session_root(&data, id).exists(), "deleting the session removes its old Pi state and sandbox files");
        remove_session_state(&data, id).unwrap();
    }

    #[test]
    fn the_year_and_month_shard_comes_from_the_id() {
        assert_eq!(year_month_of_id("251202-abcd"), Some(("2025".into(), "12".into())));
        assert_eq!(year_month_of_id("260101-abcd"), Some(("2026".into(), "01".into())));
        assert_eq!(year_month_of_id("251302-abcd"), None, "month 13 is not a month");
        assert_eq!(year_month_of_id("not-an-id"), None);
        assert_eq!(
            chat_transcript_path(Path::new("/data"), "demo", "251202-abcd"),
            PathBuf::from("/data/sessions/chat/demo/2025/12/251202-abcd/transcript.jsonl")
        );
        assert_eq!(
            transcript_path(Path::new("/data"), "agent", "demo", "251202-abcd"),
            PathBuf::from("/data/sessions/agent/demo/251202-abcd/transcript.jsonl")
        );
        assert_eq!(
            task_round_transcript_path(Path::new("/data"), "251202-abcd", "review", 2),
            PathBuf::from("/data/sessions/tasks/2025/12/251202-abcd/review-2.jsonl")
        );
        assert_eq!(
            attachments_dir(Path::new("/data"), "chat", "demo", "251202-abcd"),
            PathBuf::from("/data/sessions/chat/demo/2025/12/251202-abcd/attachments")
        );
    }
