fn test_jobs(dir: &Path) -> Arc<Jobs> {
    Jobs::open(dir.join("control/jobs"), dir.join("state/jobs"), JobSettings { wait_s: 10, timeout_s: 600 }, "chat:test").unwrap()
}

async fn run_tool(tool: &Arc<dyn rpi_agent::AgentTool>, command: &str) -> Result<AgentToolResult, AgentError> {
    tool.execute("call", json!({"command": command}), CancellationToken::new(), Arc::new(|_| {})).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_that_ends_within_the_wait_returns_inline_exactly_as_rpis_bash_tool() {
    let data = test_dir("sessions-job-inline");
    let ws = data.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let jobs = Jobs::open(data.join("control/jobs"), data.join("state/jobs"), JobSettings { wait_s: 10, timeout_s: 600 }, "chat:test").unwrap();
    let env = CommandEnv { shell: PathBuf::from(HOST_SHELL), env: None, cwd: ws.clone() };
    let mine: Arc<dyn rpi_agent::AgentTool> = Arc::new(JobBashTool { inner: rpi_bash_tool(&env, 600.0), jobs: jobs.clone(), command_env: env.clone(), timeout_s: 600.0 });
    let theirs = rpi_bash_tool(&env, 600.0);
    for command in [
        "echo hello",
        "sleep 1; echo ok",
        "printf 'a\\nb\\n'; exit 3",
        "printf ''",
        "printf '\\033[36mcoloured\\033[39m line\\r\\nnext\\n'",
        "seq 1 3000",
        "seq 1 20000",
        "nosuchcommand --flag",
    ] {
        let started = std::time::Instant::now();
        let a = shape(run_tool(&mine, command).await);
        let mine_took = started.elapsed();
        let b = shape(run_tool(&theirs, command).await);
        assert_eq!(a, b, "{command}");
        if command.starts_with("sleep 1") {
            assert!(a.0, "a command that ends in 1 s is an inline success: {a:?}");
            assert_eq!(a.1.trim(), "ok", "a command that ends in 1 s returns its output inline");
            assert!(mine_took < Duration::from_secs(5), "inline, not a job: {mine_took:?}");
        }
    }
    assert!(run_tool(&mine, "echo hi").await.unwrap().details.get("job").is_none(), "an inline result announces no job");
    assert!(jobs.records().is_empty(), "an inline command is not a job");
    async fn over(tool: &Arc<dyn rpi_agent::AgentTool>) -> (bool, String, Value) {
        let mut params = json!({"command": "printf before; sleep 5"});
        params["timeout"] = json!(2);
        shape(tool.execute("call", params, CancellationToken::new(), Arc::new(|_| {})).await)
    }
    let mine_over = over(&mine).await;
    assert!(mine_over.1.contains("Command timed out after 2s") && mine_over.1.contains("before"), "{:?}", mine_over);
    assert_eq!(mine_over, over(&theirs).await);
    let gone = run_tool(&mine, "printf x; exit 2").await;
    let AgentError::StructuredTool(failed) = gone.err().expect("a non-zero exit is a structured failure") else { panic!() };
    assert_eq!(failed.details["failure_kind"], "command_failed");
    assert_eq!(failed.details["exit_code"], 2);
    let _ = std::fs::remove_dir_all(data);
}

fn message_text(message: &Value) -> String {
    if let Some(text) = message["content"].as_str() {
        return text.to_owned();
    }
    message["content"].as_array().map(|blocks| blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

fn job_turn_script(command: &str) -> Vec<String> {
    let call = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": "call-1",
            "function": {"name": "bash", "arguments": json!({"command": command}).to_string()}
        }]}, "finish_reason": "tool_calls"}]}),
    );
    vec![
        call,
        sse_text("Started; I will wait to be told.", "stop") + "data: [DONE]\n\n",
        sse_text("The job ended well.", "stop") + "data: [DONE]\n\n",
    ]
}

fn job_turn_input(s: &SessionRow, ws: &Path, wait_s: u64, timeout_s: u64) -> SessionTurnInput {
    let mut input = fake_input(s, ws, "run the long thing", "clean");
    input.permission = FULL_ACCESS.into();
    input.job_wait_s = wait_s;
    input.bash_timeout_s = timeout_s;
    input
}

async fn job_turn(tag: &str, command: &str, wait_s: u64, timeout_s: u64) -> (TurnOutcome, Vec<(Duration, StreamEvent)>, Vec<Value>, Vec<SessionMessageRow>, PathBuf) {
    let (ws, store, s, _) = fake_turn_setup(tag).await;
    let (url, _calls, bodies) = scripted_gateway_recording(job_turn_script(command)).await;
    let gateway = Gateway::with_proxy(&url, &url);
    let turns = RunningTurns::default();
    let _r = turns.claim(&s.id, "demo").await.unwrap();
    let input = job_turn_input(&s, &ws, wait_s, timeout_s);
    let started = std::time::Instant::now();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let clock = started;
    let outcome = tokio::time::timeout(Duration::from_secs(timeout_s + 60), run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, Vec::new(), move |ev| { let at = clock.elapsed(); let _ = tx.send((at, ev)); }))
        .await
        .expect("the turn ends once the job's exit was answered");
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    let requests = bodies.lock().unwrap().clone();
    let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
    let table = ws.join("sessions").join(&s.id).join("control").join("jobs");
    turns.release(&s.id).await;
    (outcome, events, requests, rows, table)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_that_sleeps_30_s_returns_a_job_within_11_s_and_its_exit_is_delivered_as_a_message() {
    let started = std::time::Instant::now();
    let (outcome, events, requests, rows, table) = job_turn("sessions-job-30s", "sleep 30 && echo done", 10, 600).await;
    assert!(started.elapsed() >= Duration::from_secs(30), "the turn waited for the job: {:?}", started.elapsed());
    let bash_start = events
        .iter()
        .find(|(_, e)| matches!(e, StreamEvent::Tool { phase, name, .. } if phase == "start" && name == "bash"))
        .expect("the bash call starts")
        .0;
    let job_line = events.iter().find(|(_, e)| matches!(e, StreamEvent::Tool { phase, name, summary, .. } if phase == "end" && name == "bash" && summary.starts_with("job 1 started")));
    let (job_at, _) = job_line.expect("the bash call returned a job line");
    let waited = *job_at - bash_start;
    assert!(waited >= Duration::from_secs(10) && waited < Duration::from_secs(11), "a command that sleeps 30 s returns a job within 11 s of the call: {waited:?}");
    let exit = events.iter().find(|(_, e)| matches!(e, StreamEvent::Job { phase, summary, .. } if phase == "end" && summary.starts_with("job 1 finished · exit 0 · last 1 line:\ndone")));
    let (exit_at, _) = exit.expect("the exit is announced");
    assert!(*exit_at >= Duration::from_secs(30), "the exit is announced when the job ends: {exit_at:?}");
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(outcome.text, "The job ended well.");
    assert_eq!(requests.len(), 3, "the tool round, the wait, and the answer after the exit");
    let last_input = message_text(requests[2]["messages"].as_array().unwrap().last().unwrap());
    assert_eq!(last_input, "job 1 finished · exit 0 · last 1 line:\ndone", "the exit is the model's next input after its own message");
    assert!(!requests[1].to_string().contains("job 1 finished"), "the model was not held for the exit: it answered first");
    let assistant = rows.iter().find(|r| r.role == "assistant").expect("the assistant turn");
    assert!(assistant.text.contains("Started; I will wait to be told.") && assistant.text.contains("The job ended well."), "{}", assistant.text);
    assert!(!rows.iter().any(|r| r.role == "user" && r.text.starts_with("job 1 finished")), "the exit is the loop's input, not a message of the person's: {rows:?}");
    let calls = assistant.tool_calls.as_ref().and_then(Value::as_array).unwrap();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0]["name"], "bash");
    assert!(calls[0]["result"].as_str().unwrap().starts_with("job 1 started · still running · 0 lines so far"), "{}", calls[0]["result"]);
    assert_eq!(calls[1]["name"], "job 1");
    assert!(calls[1]["result"].as_str().unwrap().starts_with("job 1 finished · exit 0"), "{}", calls[1]["result"]);
    assert_eq!(calls[1]["is_error"], false);
    let records = read_table(&table);
    assert_eq!((records.len(), records[0].status.as_str(), records[0].exit_code), (1, "finished", Some(0)));
    assert_eq!(std::fs::read_to_string(&records[0].output).unwrap(), "done\n", "the job's output file holds what it printed");
}

fn gated_command(go: &Path, then: &str) -> String {
    format!("until [ -e '{}' ] || [ $SECONDS -ge 120 ]; do sleep 0.1; done; {then}", go.display())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_waits_for_its_job_and_goes_on_with_the_exit_and_a_steer_arriving_in_the_wait() {
    let (ws, store, s, _) = fake_turn_setup("sessions-job-steer-in-wait").await;
    let go = ws.join("job-go");
    let (url, calls, bodies) = scripted_gateway_recording(job_turn_script(&gated_command(&go, "echo quick"))).await;
    let gateway = Gateway::with_proxy(&url, &url);
    let turns = RunningTurns::default();
    let running = turns.claim(&s.id, "demo").await.unwrap();
    let input = job_turn_input(&s, &ws, 1, 600);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let turn_running = turns.clone();
    let turn_session = s.clone();
    let turn_ws = ws.clone();
    let handle = tokio::spawn({
        let store = store.reopen().unwrap();
        let gateway = gateway.clone();
        let input = input.clone();
        async move { run_turn(&store, &gateway, &turn_running, &info(&turn_session), &turn_ws, &input, Vec::new(), move |ev| { let _ = tx.send(ev); }).await }
    });
    let runner_waits_for_the_job = |calls: &AtomicUsize, running: &Running, n: usize| {
        calls.load(Ordering::SeqCst) >= n && running.jobs_open().is_some_and(|j| j.is_waiting())
    };
    wait_until("the runner waits for the job", || runner_waits_for_the_job(&calls, &running, 2)).await;
    assert!(!go.exists(), "the job cannot have ended: nothing let it");
    let entry = running.steer("and what took so long?".into(), Vec::new()).await.expect("the running turn took the steer");
    assert!(entry.is_some(), "a steer in the wait stays queued for the continuation");
    wait_until("after the steer's answer the runner waits for the job again", || runner_waits_for_the_job(&calls, &running, 3)).await;
    std::fs::write(&go, "").unwrap();
    let outcome = within_budget("the turn ends", handle).await.unwrap();
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(events.iter().any(|e| matches!(e, StreamEvent::Steered(t) if t == "and what took so long?")), "{events:?}");
    let requests = bodies.lock().unwrap().clone();
    assert_eq!(requests.len(), 4, "the tool round, the wait, the continuation the steer woke, and the one the exit did");
    let after_steer = message_text(requests[2]["messages"].as_array().unwrap().last().unwrap());
    assert_eq!(after_steer, "and what took so long?", "the steer is delivered by the continuation it woke");
    let after_exit = message_text(requests[3]["messages"].as_array().unwrap().last().unwrap());
    assert!(after_exit.starts_with("job 1 finished · exit 0 · last 1 line:\nquick"), "then the exit: {after_exit}");
    turns.release(&s.id).await;
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn job_status_and_job_wait_answer_as_specified() {
    let data = test_dir("sessions-job-tools");
    let ws = data.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let jobs = Jobs::open(data.join("control/jobs"), data.join("state/jobs"), JobSettings { wait_s: 1, timeout_s: 600 }, "chat:test").unwrap();
    let tools = session_tools(FULL_ACCESS, None, &ws, 600.0, &jobs).unwrap();
    let bash = tools.iter().find(|t| t.schema().name == "bash").unwrap();
    let status = tools.iter().find(|t| t.schema().name == "job_status").unwrap();
    let wait = tools.iter().find(|t| t.schema().name == "job_wait").unwrap();
    let started = std::time::Instant::now();
    let go = ws.join("job-go");
    let job = run_tool(bash, &gated_command(&go, "echo late")).await.expect("a long command is a job, not an error");
    assert!(started.elapsed() < Duration::from_secs(3), "the call returns at the wait: {:?}", started.elapsed());
    let text = tool_text(&job);
    assert!(text.starts_with("job 1 started · still running · 0 lines so far"), "{text}");
    assert_eq!(job.details["job"]["id"], 1);
    let started = std::time::Instant::now();
    let seen = status.execute("c", json!({"id": 1}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(1), "job_status answers at once");
    assert!(tool_text(&seen).starts_with("job 1 · running for "), "{}", tool_text(&seen));
    assert!(tool_text(&seen).contains(" · 0 lines\nno output yet"), "{}", tool_text(&seen));
    let waiting = tokio::spawn({
        let wait = wait.clone();
        async move {
            let started = std::time::Instant::now();
            let answer = wait.execute("c", json!({"id": 1}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
            (started.elapsed(), answer)
        }
    });
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!waiting.is_finished(), "job_wait does not answer while the job runs");
    std::fs::write(&go, "").unwrap();
    let (waited_for, waited) = tokio::time::timeout(Duration::from_secs(6), waiting).await.expect("job_wait ends when the job does, not at the end of its own window").unwrap();
    assert!(waited_for >= Duration::from_millis(800), "job_wait waited for the job: {waited_for:?}");
    assert!(tool_text(&waited).starts_with("job 1 · finished · exit 0 · "), "{}", tool_text(&waited));
    assert!(tool_text(&waited).ends_with("last 1 line:\nlate"), "{}", tool_text(&waited));
    let unknown = status.execute("c", json!({"id": 99}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap_err();
    assert!(unknown.to_string().contains("no job 99"), "{unknown}");
    let _ = std::fs::remove_dir_all(data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_job_timeout_kills_the_group_and_delivers_a_timeout() {
    let data = test_dir("sessions-job-timeout");
    let ws = data.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let jobs = Jobs::open(data.join("control/jobs"), data.join("state/jobs"), JobSettings { wait_s: 1, timeout_s: 3 }, "chat:test").unwrap();
    let tools = session_tools(FULL_ACCESS, None, &ws, 3.0, &jobs).unwrap();
    let bash = tools.iter().find(|t| t.schema().name == "bash").unwrap();
    let called_at = std::time::Instant::now();
    let job = run_tool(bash, "printf before; sleep 8; printf sentinel_done").await.unwrap();
    let pid = job.details["job"]["pid"].as_u64().unwrap() as u32;
    let deadline = called_at + Duration::from_secs(7);
    let exit = loop {
        if let Some(exit) = jobs.take_pending().pop() {
            break exit;
        }
        assert!(std::time::Instant::now() < deadline, "the timeout ends the job");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let ended_after = called_at.elapsed();
    assert!(ended_after >= Duration::from_millis(2800) && ended_after < Duration::from_secs(3500), "the job ended at its timeout: {ended_after:?}");
    assert_eq!((exit.status.as_str(), exit.reason.as_deref()), ("timed_out", Some("timed out after 3 s")));
    let view = jobs.view(exit.id).unwrap();
    assert!(crate_exit_message(&exit, &view).starts_with("job 1 timed out after 3 s · last 1 line:\nbefore"), "{}", crate_exit_message(&exit, &view));
    let status = tools.iter().find(|t| t.schema().name == "job_status").unwrap();
    let seen = status.execute("c", json!({"id": 1}), CancellationToken::new(), Arc::new(|_| {})).await.unwrap();
    assert!(tool_text(&seen).starts_with("job 1 · timed out after 3 s · "), "job_status answers the timeout: {}", tool_text(&seen));
    if can_kill_a_child_group() {
        assert!(!view.tail.contains("sentinel_done"), "the group was killed before the command went on: {:?}", view.tail);
        assert!(!sandbar_agent::procs::alive(pid), "the process group is gone");
    } else {
        eprintln!("this process cannot signal its children (it runs under a sandbox): the kill itself waits for the host");
    }
    let _ = std::fs::remove_dir_all(data);
}

fn crate_exit_message(record: &JobRecord, view: &sandbar_agent::jobs::JobView) -> String {
    sandbar_agent::tools::job_exit_message(record, view)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_turn_stops_its_jobs_and_the_table_and_transcript_say_so() {
    let (ws, store, s, _) = fake_turn_setup("sessions-job-stop").await;
    let (url, calls, _bodies) = scripted_gateway_recording(job_turn_script("sleep 30")).await;
    let gateway = Gateway::with_proxy(&url, &url);
    let turns = RunningTurns::default();
    let running = turns.claim(&s.id, "demo").await.unwrap();
    let input = job_turn_input(&s, &ws, 1, 600);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let turn_running = turns.clone();
    let turn_session = s.clone();
    let turn_ws = ws.clone();
    let handle = tokio::spawn({
        let store = store.reopen().unwrap();
        let gateway = gateway.clone();
        let input = input.clone();
        async move { run_turn(&store, &gateway, &turn_running, &info(&turn_session), &turn_ws, &input, Vec::new(), move |ev| { let _ = tx.send(ev); }).await }
    });
    wait_until("the turn's model calls started and its job is waited on", || {
        calls.load(Ordering::SeqCst) >= 2 && running.jobs_open().is_some_and(|j| j.is_waiting())
    })
    .await;
    let jobs = running.jobs_open().expect("the turn opened its jobs");
    let pid = jobs.running()[0].pid;
    assert!(stop_turn(&turns, &s.id).await);
    let started = std::time::Instant::now();
    let outcome = within_budget("a stop ends the turn without waiting for the job", handle).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
    assert_eq!(outcome.status, "stopped", "{:?}", outcome.error);
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    let ended = events.iter().find_map(|e| match e {
        StreamEvent::Job { id, phase, summary, .. } if *id == 1 && phase == "end" => Some(summary.clone()),
        _ => None,
    });
    assert_eq!(ended.as_deref(), Some("job 1 stopped · stopped by a person"), "the stream ends the job's row with why: {events:?}");
    let records = read_table(&jobs.dir());
    assert_eq!((records.len(), records[0].status.as_str(), records[0].reason.as_deref()), (1, "stopped", Some("stopped by a person")));
    if can_kill_a_child_group() {
        assert!(!sandbar_agent::procs::alive(pid), "the job's process is gone");
    }
    let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
    let assistant = rows.iter().find(|r| r.role == "assistant").unwrap();
    let calls = assistant.tool_calls.as_ref().and_then(Value::as_array).unwrap();
    let job = calls.iter().find(|c| c["name"] == "job 1").expect("the job row stands on the turn that started it: {calls}");
    assert_eq!(job["result"], "job 1 stopped · stopped by a person");
    assert_eq!(job["is_error"], true);
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bash_call_streams_its_description_its_whole_command_and_its_whole_result() {
    let (ws, store, s, _) = fake_turn_setup("sessions-bash-description").await;
    let long = "x".repeat(450);
    let command = format!("printf '{long}' |\n  tr x y");
    let call = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": "call-1",
            "function": {"name": "bash", "arguments": json!({"command": command, "description": "Print the long line"}).to_string()}
        }]}, "finish_reason": "tool_calls"}]}),
    );
    let (url, _calls) = scripted_gateway(vec![call, sse_text("Done.", "stop") + "data: [DONE]\n\n"]).await;
    let gateway = Gateway::with_proxy(&url, &url);
    let turns = RunningTurns::default();
    let _r = turns.claim(&s.id, "demo").await.unwrap();
    let mut input = fake_input(&s, &ws, "print the long line", "clean");
    input.permission = FULL_ACCESS.into();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let outcome = within_budget("the turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, Vec::new(), move |ev| {
        let _ = tx.send(ev);
    }))
    .await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    let start = events
        .iter()
        .find_map(|e| match e { StreamEvent::Tool { phase, name, description, arguments, .. } if phase == "start" && name == "bash" => Some((description.clone(), arguments.clone())), _ => None })
        .expect("the bash call starts");
    assert_eq!(start.0.as_deref(), Some("Print the long line"), "the event carries the description");
    assert_eq!(start.1, Some(json!({"command": command, "description": "Print the long line"})), "the event carries the whole arguments, the command on every line");
    let end = events
        .iter()
        .find_map(|e| match e { StreamEvent::Tool { phase, name, summary, .. } if phase == "end" && name == "bash" => Some(summary.clone()), _ => None })
        .expect("the bash call ends");
    assert_eq!(end.trim_end(), "y".repeat(450), "the event carries the whole result, past the old 400-character preview");
    turns.release(&s.id).await;
    let _ = std::fs::remove_dir_all(ws);
}
