    use super::*;
    use std::fs::OpenOptions;

    #[test]
    fn a_table_round_trips_and_a_row_without_a_status_is_running() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_table(dir.path()).is_empty());
        let records = vec![JobRecord { id: 1, pid: 42, command: "sleep 1".into(), started_ms: 1_000, output: dir.path().join("1.log"), status: "running".into(), exit_code: None, finished_ms: None, reason: None, turn: "chat:s".into() }];
        write_table(dir.path(), &records);
        let back = read_table(dir.path());
        assert_eq!((back.len(), back[0].id, back[0].pid, back[0].status.as_str()), (1, 1, 42, "running"));
        fs::write(table_path(dir.path()), json!([{"id": 9, "pid": 7, "command": "x", "started_ms": 5, "output": "/tmp/9.log"}]).to_string()).unwrap();
        let bare = read_table(dir.path());
        assert_eq!((bare[0].id, bare[0].status.as_str()), (9, "running"), "a bare array is read too");
    }

    #[test]
    fn the_sentences_read_as_specified() {
        let mut record = JobRecord { id: 7, pid: 1, command: "sleep 40 && echo done".into(), started_ms: 0, output: PathBuf::new(), status: "running".into(), exit_code: None, finished_ms: None, reason: None, turn: String::new() };
        assert_eq!(started_line(&record, 0, ""), "job 7 started · still running · 0 lines so far");
        assert_eq!(started_line(&record, 1, "first\nsecond\n"), "job 7 started · still running · 1 line so far\nfirst\nsecond");
        assert_eq!(status_line(&record, 37_000, 120, "earlier\nlast\n"), "job 7 · running for 37 s · 120 lines\nlast 2 lines:\nearlier\nlast");
        record.status = "finished".into();
        record.exit_code = Some(0);
        record.finished_ms = Some(40_000);
        assert_eq!(exit_message(&record, 40_000, 1, "done\n"), "job 7 finished · exit 0 · last 1 line:\ndone");
        assert_eq!(exit_message(&record, 40_000, 0, ""), "job 7 finished · exit 0 · no output");
        assert_eq!(exit_message(&record, 40_000, 100, "a\nb\n"), "job 7 finished · exit 0 · last 2 lines of 100:\na\nb");
        assert_eq!(status_line(&record, 40_000, 1, "done\n"), "job 7 · finished · exit 0 · 1 line\nlast 1 line:\ndone");
        record.status = "timed_out".into();
        record.reason = Some("timed out after 600 s".into());
        assert!(exit_message(&record, 600_000, 0, "").starts_with("job 7 timed out after 600 s"), "{}", exit_message(&record, 0, 0, ""));
        record.status = "stopped".into();
        record.reason = Some("the turn ended".into());
        assert_eq!(record.exit_headline(0), "job 7 stopped · the turn ended");
        record.status = "finished".into();
        record.exit_code = None;
        assert_eq!(record.exit_headline(0), "job 7 finished · exit unknown");
    }

    #[test]
    fn the_last_lines_come_in_order_and_the_count_is_right() {
        assert_eq!(last_lines("a\nb\nc\n", 2), (2, "b\nc".to_owned()));
        assert_eq!(last_lines("a\nb\nc\n", 10), (3, "a\nb\nc".to_owned()));
        assert_eq!(last_lines("", 10), (0, String::new()));
        assert_eq!(first_lines("a\nb\nc", 2), "a\nb");
    }

    #[test]
    fn the_output_state_counts_lines_like_rpi_and_strips_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.log");
        fs::write(&path, "line1\nline2\n").unwrap();
        let mut state = OutputState::default();
        state.poll(&path);
        assert_eq!(state.total_lines(), 2);
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        file.write_all(b"line3\x1b[36m coloured\x1b[39m\r\ncaf\xc3").unwrap();
        drop(file);
        state.poll(&path);
        assert_eq!(state.total_lines(), 4, "an unfinished last line counts");
        assert_eq!(state.last_line_bytes(), 3, "the unfinished line's bytes so far");
        assert!(state.tail().ends_with("line3 coloured\ncaf"), "{:?}", state.tail());
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"\xa9\n").unwrap();
        drop(file);
        state.poll(&path);
        state.close();
        assert!(state.tail().ends_with("caf\u{e9}\n"), "a character split across reads is decoded whole: {:?}", state.tail());
        assert_eq!(state.view().content, "line1\nline2\nline3 coloured\ncafé\n");
    }

    #[tokio::test]
    async fn a_jobs_table_registers_finishes_stops_and_answers() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::open(dir.path().join("control/jobs"), dir.path().join("state/jobs"), JobSettings { wait_s: 1, timeout_s: 60 }, "chat:s").unwrap();
        let out = jobs.new_output();
        fs::write(&out, "hello\n").unwrap();
        let record = jobs.register("echo hello", 4242, &out, CancellationToken::new(), now_ms() - 10_000);
        assert_eq!(record.id, 1, "the first job of a fresh table is job 1");
        assert!(record.output.ends_with("1.log"), "{}", record.output.display());
        assert!(jobs.has_running());
        let status = jobs.tools();
        assert_eq!(status.iter().map(|t| t.label()).collect::<Vec<_>>(), vec!["job_status", "job_wait"]);
        let bash = status[0].execute("c", json!({"id": 1}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
        let text = tool_text(&bash);
        assert!(text.starts_with("job 1 · running for 10 s · 1 line\nlast 1 line:\nhello"), "{text}");
        let gone = status[0].execute("c", json!({"id": 9}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap_err();
        assert!(gone.to_string().contains("no job 9"), "{gone}");
        let finished = jobs.finish(1, Some(0), "finished", None).unwrap();
        assert_eq!((finished.status.as_str(), finished.exit_code), ("finished", Some(0)));
        assert_eq!(jobs.take_pending().len(), 1, "the exit is handed to the runner once");
        assert!(jobs.take_pending().is_empty());
        let bash = status[1].execute("c", json!({"id": "1"}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
        let tool_text = tool_text(&bash);
        assert!(tool_text.starts_with("job 1 · finished · exit 0 · "), "{tool_text}");
        let table = read_table(&dir.path().join("control/jobs"));
        assert_eq!(table[0].status, "finished");
        let out = jobs.new_output();
        let record = jobs.register("sleep 9", 4243, &out, CancellationToken::new(), now_ms());
        assert_eq!(record.id, 2);
        let stopped = jobs.stop_all("the turn ended");
        assert_eq!((stopped.len(), stopped[0].reason.as_deref()), (1, Some("the turn ended")));
        assert_eq!(read_table(&dir.path().join("control/jobs"))[1].status, "stopped");
        jobs.finish(2, Some(0), "finished", None);
        assert_eq!(jobs.record(2).unwrap().status, "stopped");
        let mut rx = jobs.subscribe();
        jobs.stop(1, "again");
        tokio::time::timeout(Duration::from_secs(1), Jobs::wait_change(&mut rx)).await.expect("the change is seen");
    }

    fn tool_text(result: &AgentToolResult) -> String {
        result.content.iter().filter_map(|c| match c { TextContentOrImage::Text(t) => Some(t.text.clone()), _ => None }).collect::<Vec<_>>().join("\n")
    }

    #[tokio::test]
    async fn job_wait_waits_its_window_for_a_running_job_and_answers_at_once_for_a_finished_one() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::open(dir.path().join("control/jobs"), dir.path().join("state/jobs"), JobSettings { wait_s: 1, timeout_s: 600 }, "chat:s").unwrap();
        let window = Duration::from_millis(300);
        let wait = JobWaitTool::new(&jobs, window);
        let production = JobWaitTool::new(&jobs, Duration::from_secs(JOB_WAIT_S));
        assert!(production.schema.description.contains(&format!("up to {JOB_WAIT_S} s")), "the description names the window: {}", production.schema.description);
        assert!(JOB_WAIT_S < crate::types::DEFAULT_AGENT_STALL_S / 2, "the wait, with the model call before it, must fit in a round's stall window");
        let out = jobs.new_output();
        let record = jobs.register("sleep 20", 4242, &out, CancellationToken::new(), now_ms());
        let started = Instant::now();
        let answer = wait.execute("c", json!({"id": record.id}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
        assert!(started.elapsed() >= window, "a running job is waited for, to the end of the window: {:?}", started.elapsed());
        assert!(tool_text(&answer).starts_with("job 1 · running for"), "{}", tool_text(&answer));
        jobs.finish(record.id, Some(3), "finished", None);
        let started = Instant::now();
        let answer = wait.execute("c", json!({"id": record.id}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
        assert!(started.elapsed() < window, "a finished job answers at once: {:?}", started.elapsed());
        assert!(tool_text(&answer).starts_with("job 1 · finished · exit 3"), "{}", tool_text(&answer));
    }

    #[tokio::test]
    async fn job_wait_answers_once_when_the_job_ends_within_its_window() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::open(dir.path().join("control/jobs"), dir.path().join("state/jobs"), JobSettings { wait_s: 1, timeout_s: 600 }, "chat:s").unwrap();
        let wait = JobWaitTool::new(&jobs, Duration::from_secs(JOB_WAIT_S));
        let out = jobs.new_output();
        fs::write(&out, "half way\n").unwrap();
        let record = jobs.register("sleep 20", 4242, &out, CancellationToken::new(), now_ms());
        let output = record.output.clone();
        let ender = {
            let jobs = jobs.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                fs::write(&output, "half way\ndone\n").unwrap();
                jobs.finish(record.id, Some(0), "finished", None)
            })
        };
        let started = Instant::now();
        let answer = wait.execute("c", json!({"id": record.id}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
        ender.await.unwrap();
        assert!(started.elapsed() >= Duration::from_millis(200) && started.elapsed() < Duration::from_secs(5), "the wait ends with the job, not at its window: {:?}", started.elapsed());
        assert!(tool_text(&answer).starts_with("job 1 · finished · exit 0 · "), "{}", tool_text(&answer));
        assert!(tool_text(&answer).ends_with("last 2 lines:\nhalf way\ndone"), "{}", tool_text(&answer));
        let started = Instant::now();
        let again = wait.execute("c", json!({"id": record.id}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(2) && tool_text(&again) == tool_text(&answer), "a second call on the ended job answers the same, at once: {:?}", started.elapsed());
    }

    #[tokio::test]
    async fn job_wait_stops_with_the_rounds_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let jobs = Jobs::open(dir.path().join("control/jobs"), dir.path().join("state/jobs"), JobSettings { wait_s: 1, timeout_s: 600 }, "chat:s").unwrap();
        let wait = JobWaitTool::new(&jobs, Duration::from_secs(JOB_WAIT_S));
        let out = jobs.new_output();
        let record = jobs.register("sleep 20", 4242, &out, CancellationToken::new(), now_ms());
        let signal = CancellationToken::new();
        let stopper = {
            let signal = signal.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                signal.cancel();
            })
        };
        let started = Instant::now();
        let error = wait.execute("c", json!({"id": record.id}), signal, Arc::new(|_| {})).await.unwrap_err();
        stopper.await.unwrap();
        assert!(matches!(error, AgentError::Abort), "the cancelled wait stops with the round's abort: {error}");
        assert!(started.elapsed() < Duration::from_secs(5), "the wait stops at the cancellation, not at its window: {:?}", started.elapsed());
        assert!(jobs.record(record.id).is_some_and(|r| r.is_running()), "the wait leaves the job to the round's stop");
    }

    #[test]
    fn a_finished_jobs_output_file_keeps_its_last_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("1.log");
        let head = "x".repeat(MAX_OUTPUT_FILE_BYTES as usize + 4096);
        fs::write(&path, format!("{head}\nthe end\n")).unwrap();
        trim_output(&path);
        let kept = fs::read_to_string(&path).unwrap();
        assert!(kept.ends_with("the end\n"), "{kept:?}");
        assert!(kept.starts_with("xxxx"), "the tail is what is kept: {kept:?}");
        assert!(kept.len() <= MAX_OUTPUT_FILE_BYTES as usize, "{}", kept.len());
        fs::write(&path, "small\n").unwrap();
        trim_output(&path);
        assert_eq!(fs::read_to_string(&path).unwrap(), "small\n", "a small file is left as it is");
    }

    #[test]
    fn opening_a_table_settles_a_running_row_whose_process_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let jobs_dir = dir.path().join("control/jobs");
        fs::create_dir_all(&jobs_dir).unwrap();
        let output = jobs_dir.join("4.log");
        fs::write(&output, "half\n").unwrap();
        write_table(&jobs_dir, &[JobRecord { id: 4, pid: dead_pid(), command: "sleep 9".into(), started_ms: now_ms() - 90_000, output, status: "running".into(), exit_code: None, finished_ms: None, reason: None, turn: "chat:s:1".into() }]);
        let jobs = Jobs::open(&jobs_dir, dir.path().join("state/jobs"), JobSettings::default(), "chat:s:2").unwrap();
        assert!(!jobs.has_running(), "the old row is not this turn's job");
        assert!(!jobs.own_stopped().iter().any(|r| r.id == 4));
        let table = read_table(&jobs_dir);
        assert_eq!((table[0].status.as_str(), table[0].exit_code), ("finished", None));
        assert!(table[0].reason.as_deref().unwrap().contains("the turn that watched it ended"), "{}", table[0].reason.as_deref().unwrap_or(""));
        let view = jobs.view(4).unwrap();
        assert_eq!((view.record.status.as_str(), view.lines), ("finished", 1));
        let out = jobs.new_output();
        let record = jobs.register("echo hi", 4242, &out, CancellationToken::new(), now_ms());
        assert_eq!(record.id, 5);
        assert!(jobs.has_running());
    }

    #[test]
    fn the_sweep_finds_a_jobs_table_under_a_directory_and_stops_its_job() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("run/state/agent-1-control/jobs");
        fs::create_dir_all(&state).unwrap();
        let output = state.join("1.log");
        fs::write(&output, "partial\n").unwrap();
        let dead = dead_pid();
        write_table(&state, &[JobRecord { id: 1, pid: dead, command: "sleep 1".into(), started_ms: 0, output, status: "running".into(), exit_code: None, finished_ms: None, reason: None, turn: "t".into() }]);
        let run = dir.path().join("run");
        let found = stop_jobs_under(&[run.as_path()], Duration::from_millis(300), "stopped when its task closed");
        assert_eq!(found.len(), 1, "the sweep reads the table under the task's run directory");
        assert_eq!((found[0]["pid"].as_u64(), found[0]["job"].as_u64(), found[0]["stopped"].as_bool()), (Some(dead as u64), Some(1), Some(true)));
        let table = read_table(&state);
        assert_eq!((table[0].status.as_str(), table[0].reason.as_deref()), ("stopped", Some("stopped when its task closed")));
        assert!(stop_jobs_under(&[run.as_path()], Duration::from_millis(10), "again").is_empty(), "nothing running: nothing found");
    }

    #[test]
    fn a_pid_is_the_jobs_only_while_its_command_line_still_names_the_command() {
        let other = std::process::Command::new("sh").args(["-c", "sleep 5"]).spawn().unwrap();
        let pid = other.id();
        if command_line(pid).is_none() {
            eprintln!("this process cannot read another's command line (it runs under a sandbox); skipping the pid check");
            return;
        }
        assert!(pid_is_job(pid, "sleep 5"), "the process's own command");
        assert!(pid_is_job(pid, "  sleep 5"), "leading space is not part of the command");
        assert!(!pid_is_job(pid, "make test"), "another command on the same number is not the job's");
        assert!(pid_is_job(pid, ""), "a row that names no command is taken for the job's");
        drop(other);
        assert!(pid_is_job(dead_pid(), "make"), "a pid that is gone is nothing to kill: the row is settled as gone");
    }

    fn dead_pid() -> u32 {
        let mut child = std::process::Command::new("sh").args(["-c", "exit 0"]).spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    #[tokio::test]
    async fn a_restart_marks_a_dead_job_finished_and_queues_its_output() {
        let dir = tempfile::tempdir().unwrap();
        let jobs_dir = dir.path().join("sessions/251203-abcd/control/jobs");
        fs::create_dir_all(&jobs_dir).unwrap();
        let output = jobs_dir.join("7.log");
        fs::write(&output, "built\ntested\ndone\n").unwrap();
        write_table(&jobs_dir, &[
            JobRecord { id: 7, pid: dead_pid(), command: "make".into(), started_ms: now_ms() - 60_000, output, status: "running".into(), exit_code: None, finished_ms: None, reason: None, turn: "chat:251203-abcd".into() },
            JobRecord { id: 6, pid: dead_pid(), command: "old".into(), started_ms: 0, output: jobs_dir.join("6.log"), status: "finished".into(), exit_code: Some(0), finished_ms: Some(1), reason: None, turn: "chat:251203-abcd".into() },
        ]);
        let queued = Arc::new(StdMutex::new(Vec::new()));
        let sink = queued.clone();
        let recovered = recover_jobs(dir.path(), move |session: String, row: JobRecord, text: String| {
            let sink = sink.clone();
            async move { sink.lock().unwrap().push((session, row.id, text)); }
        })
        .await
        .unwrap();
        assert_eq!(recovered, Recovered { finished: 1, watching: 0 });
        let queued = queued.lock().unwrap().clone();
        assert_eq!(queued.len(), 1, "one message: the finished job, not the one that was already finished");
        assert_eq!((queued[0].0.as_str(), queued[0].1), ("251203-abcd", 7));
        assert_eq!(queued[0].2, "job 7 finished · exit unknown · last 3 lines:\nbuilt\ntested\ndone");
        let table = read_table(&jobs_dir);
        assert_eq!(table[0].status, "finished");
        assert!(table[0].reason.as_deref().unwrap().contains("restarted"));
        let again = recover_jobs(dir.path(), |_, _, _| async {}).await.unwrap();
        assert_eq!(again, Recovered::default());
    }
