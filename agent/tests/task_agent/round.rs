#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_runs_the_tool_and_the_next_message_before_the_report_ends_it() {
    let f = fixture("task-agent-steps", "261202-steps");
    let first = sse_text("Reading the file.") + &sse_tool("call-1", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n";
    let (url, st) = scripted_gateway(vec![first, report_body("blocked", "ran the step and stopped")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let (out, usage) = tokio::time::timeout(Duration::from_secs(30), run_with_token(&ctx, &f.input, &ctx.gateway))
        .await.expect("the fake round ends");
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    assert_eq!(st.calls.load(Ordering::SeqCst), 2, "the model is called again after the tool result");
    assert_eq!(out.turns, 2, "the round counts both model turns");
    assert_eq!(usage["requests"], 2, "the gateway measured each model call: {usage}");
    let events = st.events.lock().unwrap().clone();
    assert_eq!(events, vec![
        "issue:tok-1".to_owned(),
        "chat:tok-1:0".to_owned(),
        "chat:tok-1:1".to_owned(),
        "usage:tok-1".to_owned(),
        "revoke:tok-1".to_owned(),
    ], "the token is revoked once, after the report and the stream: {events:?}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_whose_provider_throttled_twice_records_each_wait_and_the_figures_carry_them() {
    let f = fixture("task-agent-waits", "261205-wa1t");
    let quota = r#"{"error":{"code":"1308","message":"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18"}}"#.to_owned();
    let (url, st) = refusing_gateway(vec![report_body("blocked", "waited for the provider, then reported")], vec![(429, quota.clone()), (429, quota)]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let (out, _usage) = tokio::time::timeout(Duration::from_secs(60), run_with_token(&ctx, &f.input, &ctx.gateway))
        .await.expect("the throttled round ends");
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    assert_eq!(st.calls.load(Ordering::SeqCst), 3, "two refusals, then the answer");
    let entries = sandbar_agent::history::transcript_entries(&out.transcript).await.unwrap();
    let waits: Vec<(usize, Wait)> = entries.iter().enumerate().filter_map(|(i, entry)| {
        let Entry::Custom(custom) = entry else { return None };
        (custom.custom_type == sandbar_agent::transcript::WAIT_ENTRY_TYPE).then(|| (i, serde_json::from_value(custom.data.clone().unwrap_or_default()).unwrap()))
    }).collect();
    assert_eq!(waits.len(), 2, "one entry per wait, and no more: {waits:?}");
    let (first_at, first) = waits[0].clone();
    let (second_at, second) = waits[1].clone();
    assert_eq!((first.kind, first.attempt, first.answered_to.as_str()), (WaitKind::ThrottleWait, 1, "http 429"));
    assert_eq!((second.kind, second.attempt, second.answered_to.as_str()), (WaitKind::ThrottleWait, 2, "http 429"));
    assert!(first.waited_s >= 2.0 && second.waited_s >= 4.0, "the harness's backoff, 2 s then 4 s: {first:?} {second:?}");
    assert!(first_at < second_at);
    let own = &entries[second_at + 1];
    let Entry::Message(message) = own else { panic!("the call's own entry follows the waits: {own:?}") };
    assert!(matches!(message.message, rpi_agent::AgentMessage::Assistant(_)), "{:?}", message.message);
    assert!(!entries[second_at + 1..].iter().any(|e| matches!(e, Entry::Custom(c) if c.custom_type == sandbar_agent::transcript::WAIT_ENTRY_TYPE)), "no wait after the answer");
    let total = first.waited_s + second.waited_s;
    assert_eq!((out.waits.throttle_waits, out.waits.retries, out.waits.transport_fallbacks), (2, 0, 0));
    assert!(out.waits.total_s >= 6.0, "{}", out.waits.total_s);
    assert!((out.waits.total_s - total).abs() < 0.002, "{} vs {total}", out.waits.total_s);
    let fields = out.waits.fields().expect("the round waited");
    assert!((fields["wait_s"].as_f64().unwrap() - total).abs() < 0.002, "{fields}");
    assert_eq!(fields["waits"], json!({"throttle_wait": 2}));
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_never_waits_on_a_command_its_job_exit_is_the_next_input_and_the_report_follows() {
    use sandbar_agent::tools::{CommandEnv, HOST_SHELL, JobBashTool, rpi_bash_tool};
    let f = fixture("task-agent-job", "261203-j0bR");
    let go = f.d.join("job-go");
    let command = format!("until [ -e '{}' ] || [ $SECONDS -ge 120 ]; do sleep 0.1; done; printf 'def add(a, b):\n    return a + b  # changed\n' > calc.py && echo done", go.display());
    let bash = sse_tool("call-1", "bash", json!({"command": command})) + "data: [DONE]\n\n";
    let waiting = sse_text_done("Started; I will wait to be told.") + "data: [DONE]\n\n";
    let (url, st) = scripted_gateway(vec![bash, waiting, report_body("done", "ran the long step")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let run_dir = PathBuf::from(&f.input.run_dir);
    let cwd = f.wt.clone();
    let started = std::time::Instant::now();
    let issued = ctx.gateway.issue(&f.input.task, &f.input.project, 60).await.unwrap();
    let go_at = Arc::new(StdMutex::new(None::<std::time::Instant>));
    let let_go = tokio::spawn({
        let calls = st.calls.clone();
        let go_at = go_at.clone();
        async move {
            for _ in 0..3000 {
                if calls.load(Ordering::SeqCst) >= 2 {
                    *go_at.lock().unwrap() = Some(std::time::Instant::now());
                    let _ = std::fs::write(&go, "");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    });
    let out = tokio::time::timeout(Duration::from_secs(60), run_round_with_tools(&ctx, &f.input, &issued.token, 1, None, move |jobs: &Arc<sandbar_agent::jobs::Jobs>| {
        let env = CommandEnv { shell: PathBuf::from(HOST_SHELL), env: None, cwd: cwd.clone() };
        vec![Arc::new(JobBashTool { inner: rpi_bash_tool(&env, 60.0), jobs: jobs.clone(), command_env: env, timeout_s: 60.0 })]
    }))
    .await
    .expect("the round ends once the job's exit was answered")
    .unwrap();
    let_go.await.unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(out.report["summary"], "ran the long step");
    let go_at = go_at.lock().unwrap().expect("the model's second request came in");
    assert!(started.elapsed() >= go_at - started, "the round stayed open for the job: {:?}", started.elapsed());
    let calls = st.calls.load(Ordering::SeqCst);
    assert_eq!(calls, 3, "the tool round, the wait, and the answer after the exit");
    let at = st.at.lock().unwrap().clone();
    assert!(at[1] >= started + Duration::from_secs(sandbar_agent::jobs::INLINE_WAIT_S), "the call held the model for the wait, no longer: its answer came at {:?}", at[1] - started);
    assert!(at[1] < go_at, "the model was not held for the command: its answer came at {:?}, before the job was let end at {:?}", at[1] - started, go_at - started);
    assert!(at[2] >= go_at, "the model is called again once the job ended: {:?} (let end at {:?})", at[2] - started, go_at - started);
    let bodies = st.bodies.lock().unwrap().clone();
    let after_exit = message_text(bodies[2]["messages"].as_array().unwrap().last().unwrap());
    assert_eq!(after_exit, "job 1 finished · exit 0 · last 1 line:\ndone", "the exit is the model's next input after its own message");
    assert!(!bodies[1].to_string().contains("job 1 finished"), "the model was not held for the exit: it answered first");
    assert!(bodies[1].to_string().contains("job 1 started"), "the tool result was the job line: {}", bodies[1]);
    assert_eq!(sandbar_agent::jobs::JobSettings::for_round(Some(900)), sandbar_agent::jobs::JobSettings { wait_s: sandbar_agent::jobs::INLINE_WAIT_S, timeout_s: 900 });
    assert_eq!(sandbar_agent::jobs::JobSettings::for_round(None).timeout_s, sandbar_agent::jobs::ROUND_JOB_TIMEOUT_S, "30 minutes when a round declares none");
    let records = sandbar_agent::jobs::read_table(&run_dir.join("state").join("agent-1-control").join("jobs"));
    assert_eq!((records.len(), records[0].id, records[0].status.as_str(), records[0].exit_code), (1, 1, "finished", Some(0)));
    assert_eq!(records[0].command, command);
    assert!(out.commit.is_some(), "the report after the exit committed the change the job made: {:?}", out.report);
    assert_ne!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.base, "the job's change is committed");
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    let assistant = rows.iter().find(|r| r.role == "assistant").expect("the assistant turn is in the transcript");
    let calls = assistant.tool_calls.as_ref().and_then(Value::as_array).expect("tool calls");
    assert_eq!(calls[0]["name"], "bash", "{calls:?}");
    assert!(calls[0]["result"].as_str().unwrap().starts_with("job 1 started · still running · 0 lines so far"), "{calls:?}");
    assert_eq!(calls[1]["name"], "job 1", "the job's row stands on the turn that started it: {calls:?}");
    assert!(calls[1]["result"].as_str().unwrap().starts_with("job 1 finished · exit 0"), "{calls:?}");
    assert!(!rows.iter().any(|r| r.role == "user" && r.text.starts_with("job 1 finished")), "the exit is the loop's input, not a message of a person's: {rows:?}");
    let _ = std::fs::remove_dir_all(f.d);
}

fn message_text(message: &Value) -> String {
    if let Some(text) = message["content"].as_str() {
        return text.to_owned();
    }
    message["content"].as_array().map(|blocks| blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transient_failed_attempt_is_retried_before_the_report_ends_the_round() {
    let f = fixture("task-agent-retry", "261202-retry");
    let first = sse_text("working") + &sse_error("provider returned error 503");
    let (url, st) = scripted_gateway(vec![first, report_body("blocked", "finished after a retry")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let (out, usage) = tokio::time::timeout(Duration::from_secs(30), run_with_token(&ctx, &f.input, &ctx.gateway))
        .await.expect("the fake round ends");
    assert_eq!(out.status, "blocked", "the retried run's report is the round's: {:?}", out.report);
    assert_eq!(usage["requests"], 2, "the retry is measured too: {usage}");
    assert_eq!(out.report["summary"], "finished after a retry");
    assert_eq!(st.calls.load(Ordering::SeqCst), 2, "the harness retried inside the same round");
    assert!(!st.events.lock().unwrap().iter().any(|e| e.contains("401")), "{:?}", st.events.lock().unwrap());
    let events = st.events.lock().unwrap().clone();
    assert_eq!(events.last().map(String::as_str), Some("revoke:tok-1"), "the token is revoked last: {events:?}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_that_ends_without_the_report_is_a_failed_round_after_it_closes() {
    let f = fixture("task-agent-no-report", "261202-norep");
    let (url, st) = scripted_gateway(vec![sse_text_done("I could not finish.") + "data: [DONE]\n\n"]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let (out, usage) = tokio::time::timeout(Duration::from_secs(30), run_with_token(&ctx, &f.input, &ctx.gateway))
        .await.expect("the fake round ends");
    assert_eq!(out.status, "failed");
    assert_eq!(usage["requests"], 1, "one model call was measured: {usage}");
    assert!(out.report["summary"].as_str().unwrap_or_default().contains("without a valid final_report"), "{:?}", out.report);
    assert_eq!(st.calls.load(Ordering::SeqCst), 1, "a stream without the tool is one model call");
    let events = st.events.lock().unwrap().clone();
    assert_eq!(events, vec![
        "issue:tok-1".to_owned(),
        "chat:tok-1:0".to_owned(),
        "usage:tok-1".to_owned(),
        "revoke:tok-1".to_owned(),
    ], "the token is revoked only after the stream closed: {events:?}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_report_commits_nothing_and_leaves_the_work_in_the_worktree() {
    let f = fixture("task-agent-blocked", "261202-block");
    let (url, _) = fake_gateway(&f.wt, "blocked", Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = tokio::time::timeout(Duration::from_secs(30), run_round(&ctx, &f.input, "test-token", 1, None))
        .await
        .expect("the fake round ends")
        .unwrap();
    assert_eq!(out.status, "blocked");
    assert!(out.commit.is_none(), "a blocked report commits nothing");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.base, "HEAD did not move");
    assert!(git_ok(&f.wt, &["status", "--porcelain"]).contains("M calc.py"), "the work is still uncommitted");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_over_its_explicit_wall_clock_ends_failed_with_the_named_reason() {
    let f = fixture("task-agent-timeout", "261202-time");
    let (url, _) = fake_gateway(&f.wt, "done", Duration::from_secs(30)).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.agent_timeout = Some(1);
    let started = std::time::Instant::now();
    let out = tokio::time::timeout(Duration::from_secs(10), run_round(&ctx, &input, "test-token", 1, None))
        .await
        .expect("the timeout stops the round")
        .unwrap();
    assert_eq!(out.status, "failed");
    assert_eq!(out.report["wait_reason"], "agent round timed out after 1 s");
    assert!(out.commit.is_none());
    assert!(started.elapsed() < Duration::from_secs(8), "the round stopped at its budget: {:?}", started.elapsed());
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.base, "a timed-out round commits nothing");
    assert!(out.transcript.is_file(), "the transcript keeps what the round wrote");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_absent_agent_timeout_is_no_wall_clock_limit() {
    let f = fixture("task-agent-no-timeout", "261202-notime");
    let (url, _) = fake_gateway(&f.wt, "done", Duration::from_secs(2)).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.agent_timeout = None;
    input.agent_stall_s = 10;
    let out = tokio::time::timeout(Duration::from_secs(15), run_round(&ctx, &input, "test-token", 1, None))
        .await
        .expect("a round with no wall-clock limit is not stopped after the old default")
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert!(out.commit.is_some());
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_round_ends_failed_with_the_stall_reason_and_keeps_its_transcript() {
    let f = fixture("task-agent-stall", "261202-stall");
    let (url, _) = fake_gateway(&f.wt, "done", Duration::from_secs(30)).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.agent_timeout = None;
    input.agent_stall_s = 1;
    let started = std::time::Instant::now();
    let out = tokio::time::timeout(Duration::from_secs(10), run_round(&ctx, &input, "test-token", 1, None))
        .await
        .expect("the stall detector stops the round")
        .unwrap();
    assert_eq!(out.status, "failed");
    assert_eq!(out.report["wait_reason"], "stalled for 1 s: no model call or tool result");
    assert!(out.commit.is_none());
    assert!(started.elapsed() < Duration::from_secs(8), "the round stopped at its stall deadline: {:?}", started.elapsed());
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.base, "a stalled round commits nothing");
    assert!(out.transcript.is_file(), "the transcript keeps what the round wrote");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_marker_stops_the_round_with_the_person_reason_and_keeps_the_work() {
    let f = fixture("task-agent-stop", "261202-stop");
    let run_dir = PathBuf::from(&f.input.run_dir);
    let (url, _) = fake_gateway_with_stop(&f.wt, "done", Duration::from_secs(30), Some(run_dir.join("stop"))).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.agent_timeout = None;
    input.agent_stall_s = 30;
    let out = tokio::time::timeout(Duration::from_secs(10), run_round(&ctx, &input, "test-token", 1, None))
        .await
        .expect("the stop marker stops the round")
        .unwrap();
    assert_eq!(out.status, "failed");
    assert_eq!(out.report["wait_reason"], "stopped by a person");
    assert!(!run_dir.join("stop").exists(), "the marker is consumed");
    assert!(out.transcript.is_file(), "the transcript keeps what the round wrote");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marker_left_by_a_finished_round_does_not_stop_the_next_round() {
    let f = fixture("task-agent-stale-stop", "261202-stale-stop");
    let run_dir = PathBuf::from(&f.input.run_dir);
    std::fs::write(run_dir.join("stop"), "stopped by a person").unwrap();
    let (url, _) = fake_gateway(&f.wt, "done", Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.agent_timeout = None;
    input.agent_stall_s = 30;
    let out = tokio::time::timeout(Duration::from_secs(30), run_round(&ctx, &input, "test-token", 1, None))
        .await
        .expect("the round ends")
        .unwrap();
    assert_ne!(out.report["wait_reason"], "stopped by a person", "a stale marker must not stop this round: {:?}", out.report);
    assert_eq!(out.status, "done", "the round ran to its own end: {:?}", out.report);
    assert!(!run_dir.join("stop").exists(), "the stale marker is cleared at the round's start");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_round_keeps_the_uncommitted_work_it_continues_from() {
    let f = fixture("task-agent-resume", "261202-resume");
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a + b  # kept from the stopped round\n").unwrap();
    let (url, _) = fake_gateway(Path::new(""), "done", Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.resume = true;
    input.agent_timeout = None;
    input.agent_stall_s = 30;
    input.spec = "Change calc.py.\n\ncontinue".into();
    let out = tokio::time::timeout(Duration::from_secs(15), run_round(&ctx, &input, "test-token", 2, None))
        .await
        .expect("the resumed round ends")
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    let head = git_ok(&f.wt, &["rev-parse", "HEAD"]);
    assert_ne!(head, f.base, "the continued work is committed");
    let committed = git_ok(&f.wt, &["show", &format!("{head}:calc.py")]);
    assert!(committed.contains("kept from the stopped round"), "the worktree's stopped work was kept: {committed}");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "", "the worktree is clean after the commit");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_passing_its_token_budget_runs_on_to_its_report_and_records_one_notice() {
    let f = fixture("task-agent-notice", "261202-notice");
    let (url, st) = scripted_gateway_writing(
        vec![
            sse_text_usage_tool("still working", 5_000, 5, "call-1", "read", json!({"path": "calc.py"})),
            report_body("done", "ran past the notice threshold"),
        ],
        f.wt.clone(),
    )
    .await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input;
    input.agent_timeout = None;
    input.agent_stall_s = 30;
    input.agent_token_budget = 1_000;
    let (out, _) = tokio::time::timeout(Duration::from_secs(30), run_with_token(&ctx, &input, &ctx.gateway))
        .await
        .expect("a round past its notice threshold is not stopped");
    assert_eq!(out.status, "done", "the round ran to its own report: {:?}", out.report);
    assert!(out.commit.is_some(), "the round's own end commits its work");
    assert_eq!(st.calls.load(Ordering::SeqCst), 2, "the round was not stopped at its first step");
    assert_eq!(out.turns, 2, "both model turns are counted");

    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    let notices: Vec<&str> = rows.iter().filter(|r| r.role == "system" && r.text.contains("this round used")).map(|r| r.text.as_str()).collect();
    assert_eq!(notices.len(), 1, "ONE notice line per round, not one per step: {rows:?}");
    assert!(notices[0].contains("5k tokens and 2 turns"), "the line carries the numbers: {}", notices[0]);
    let usage = rows
        .iter()
        .filter(|r| r.role == "assistant")
        .find_map(|r| r.usage.clone().filter(|u| u.get("input").and_then(Value::as_u64).is_some_and(|i| i >= 5_000)))
        .expect("the turn's usage row still carries the numbers");
    assert_eq!(usage["input"], 5_000);
    assert_eq!(usage["output"], 5);
    assert_eq!(usage["turns"], 2, "the row counts both model calls of the round's one turn");
    assert!(usage.get("cached").is_some(), "the cached count stays on the row: {usage}");
    assert!(out.transcript.is_file(), "the transcript is kept");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "", "the worktree is clean after the round's own commit");
    let _ = std::fs::remove_dir_all(f.d);
}

async fn trim_entries(path: &Path) -> Vec<sandbar_agent::trim::Trim> {
    let entries = sandbar_agent::history::transcript_entries(path).await.unwrap();
    entries.iter().filter_map(|entry| match entry {
        Entry::Custom(custom) if custom.custom_type == sandbar_agent::trim::TRIM_ENTRY_TYPE => sandbar_agent::trim::Trim::of(custom.data.as_ref()),
        _ => None,
    }).collect()
}

const NOTES: &str = "notes of the round\n";

fn results_of(body: &Value) -> Vec<String> {
    body["messages"].as_array().unwrap().iter().filter(|m| m["role"] == "tool").map(|m| message_text(m)).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_with_dead_weight_records_the_trim_and_counts_it() {
    let big = format!("{NOTES}{}", "a line of notes that goes on for a while and then some more\n".repeat(700));
    let f = fixture_with_file("task-agent-trim-dead", "261214-dead", Some(("notes.txt", &big)));
    let mut script = Vec::new();
    for i in 0..4 {
        script.push(sse_text("reading the notes") + &sse_tool(&format!("read-{i}"), "read", json!({"path": "notes.txt"})) + "data: [DONE]\n\n");
    }
    script.push(report_body("blocked", "read the notes and stopped"));
    let (url, st) = scripted_gateway(script).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let (out, _usage) = tokio::time::timeout(Duration::from_secs(60), run_with_token(&ctx, &f.input, &ctx.gateway)).await.expect("the round ends");
    let trims = trim_entries(&out.transcript).await;
    assert_eq!(trims.len(), 1, "one trim on the record: {trims:?}");
    assert_eq!(trims[0].ground, sandbar_agent::trim::Ground::DeadWeight);
    assert!(trims[0].superseded.bodies >= 1 && trims[0].superseded.bodies <= 3, "the earlier reads went, until 60% is reached: {}", trims[0].line());
    assert_eq!(out.report["trims"], json!({"count": 1, "grounds": ["dead weight"]}), "{}", out.report);
    let bodies = st.bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 5, "four reads, then the report");
    let last = results_of(&bodies[4]);
    assert_eq!(last.len(), 4);
    let stubs = last[..3].iter().filter(|r| r.starts_with("[tool result trimmed: notes of the round")).count();
    assert_eq!(stubs, trims[0].superseded.bodies, "exactly the bodies the trim took are stubs: {last:?}");
    assert!(last[3].starts_with(NOTES.trim()) && !last[3].contains("tool result trimmed"), "the latest read is whole: {}", &last[3][..40]);
    assert!(results_of(&bodies[0]).iter().chain(results_of(&bodies[1]).iter()).all(|r| !r.contains("tool result trimmed")), "the calls before the trim sent everything whole: {:?}", bodies[1]);
    let trimmed_calls = bodies.iter().filter(|b| results_of(b).iter().any(|r| r.contains("tool result trimmed"))).count();
    assert!(trimmed_calls >= 1, "the trim's stubs are on the record of what was sent");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_that_would_cross_the_window_records_a_cap_trim() {
    let big = format!("{NOTES}{}", "a line of notes that goes on for a while and then some more\n".repeat(2_400));
    let f = fixture_with_file("task-agent-trim-cap", "261214-capp", Some(("notes.txt", &big)));
    let mut script = vec![sse_text("reading the notes") + &sse_tool("read-0", "read", json!({"path": "notes.txt"})) + "data: [DONE]\n\n"];
    script.push(sse_text("reading again") + &sse_tool("read-1", "read", json!({"path": "notes.txt"})) + "data: [DONE]\n\n");
    script.push(report_body("blocked", "read the notes and stopped"));
    let catalogue = json!({"data": [{"id": "deepseek-v4-flash", "context_window": 40_000, "max_output_tokens": 2_000}]});
    let (url, st) = scripted_gateway_catalogue(script, catalogue).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let (out, _usage) = tokio::time::timeout(Duration::from_secs(60), run_with_token(&ctx, &f.input, &ctx.gateway)).await.expect("the round ends");
    let trims = trim_entries(&out.transcript).await;
    assert_eq!(trims.len(), 1, "one trim on the record: {trims:?}");
    assert_eq!(trims[0].ground, sandbar_agent::trim::Ground::Cap, "{}", trims[0].line());
    assert!(trims[0].after + 2_000 + sandbar_agent::trim::NEXT_TOOL_RESULTS_TOKENS as usize <= 40_000, "under the window less the room: {}", trims[0].after);
    assert_eq!(out.report["trims"], json!({"count": 1, "grounds": ["cap"]}), "{}", out.report);
    let bodies = st.bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 3);
    let last = results_of(&bodies[2]);
    assert!(last[0].starts_with("[tool result trimmed: notes of the round") && last[1].starts_with(NOTES.trim()), "the superseded read went, the latest stays: {last:?}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_under_both_grounds_sends_what_it_sent_and_records_nothing() {
    let big = format!("{NOTES}{}", "a line of notes\n".repeat(200));
    let f = fixture_with_file("task-agent-trim-none", "261214-none", Some(("notes.txt", &big)));
    let script = vec![
        sse_text("reading the notes") + &sse_tool("read-0", "read", json!({"path": "notes.txt"})) + "data: [DONE]\n\n",
        sse_text("reading the other file") + &sse_tool("read-1", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n",
        report_body("blocked", "read the notes and stopped"),
    ];
    let (url, st) = scripted_gateway(script).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let (out, _usage) = tokio::time::timeout(Duration::from_secs(60), run_with_token(&ctx, &f.input, &ctx.gateway)).await.expect("the round ends");
    assert!(trim_entries(&out.transcript).await.is_empty(), "no record");
    assert_eq!(out.report["trims"], json!({"count": 0, "grounds": []}), "{}", out.report);
    let bodies = st.bodies.lock().unwrap().clone();
    let last = results_of(&bodies[2]);
    assert!(last.iter().all(|r| !r.contains("tool result trimmed")), "nothing was trimmed: {last:?}");
    assert!(last[0].starts_with(NOTES.trim()) && last[1].contains("def add"), "the bodies are whole: {last:?}");
    let _ = std::fs::remove_dir_all(f.d);
}

fn texts_of(body: &Value) -> Vec<String> {
    body["messages"].as_array().unwrap().iter().map(message_text).collect()
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"].as_array().unwrap().iter().filter_map(|t| t["function"]["name"].as_str().or_else(|| t["name"].as_str())).map(str::to_owned).collect()
}

fn called_tools(body: &Value) -> Vec<String> {
    body["messages"].as_array().unwrap().iter().filter_map(|m| m["tool_calls"].as_array()).flatten().filter_map(|c| c["function"]["name"].as_str()).map(str::to_owned).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_that_drops_entries_sends_less_and_says_why() {
    let notes = format!("{NOTES}{}", "a line of notes that goes on for a while and then some more\n".repeat(60));
    let f = fixture_with_file("task-agent-self-trim", "261214-se1f", Some(("notes.txt", &notes)));
    let reason = "both files are read; their bodies are dead weight now";
    let script = vec![
        sse_text("Reading the two files.") + &sse_tool("read-a", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n",
        sse_tool("read-b", "read", json!({"path": "notes.txt"})) + "data: [DONE]\n\n",
        sse_tool("list", "context_edit", json!({})) + "data: [DONE]\n\n",
        String::new(),
        report_body("blocked", "dropped the two reads and stopped"),
    ];
    let named = Arc::new(StdMutex::new(Vec::new()));
    let sink = Arc::clone(&named);
    let responder = move |n: usize, body: &Value| -> Option<String> {
        if n != 3 {
            return None;
        }
        let listing = message_text(body["messages"].as_array().unwrap().last().unwrap());
        let id_of = |first: &str| {
            listing.lines().find(|line| line.contains(&format!(" · tool result · {first}"))).and_then(|line| line.split(" · ").next()).unwrap_or_else(|| panic!("the listing names the read of {first}:\n{listing}")).to_owned()
        };
        let ids = [id_of("def add"), id_of("notes of the round")];
        *sink.lock().unwrap() = ids.to_vec();
        Some(sse_tool("drop", "context_edit", json!({"ids": ids, "reason": reason})) + "data: [DONE]\n\n")
    };
    let (url, st) = scripted_gateway_answering(script, Arc::new(responder)).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let (out, _usage) = tokio::time::timeout(Duration::from_secs(60), run_with_token(&ctx, &f.input, &ctx.gateway)).await.expect("the round ends");
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let named = named.lock().unwrap().clone();
    assert_eq!(named.len(), 2, "the drop named two ids");
    let bodies = st.bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 5, "two reads, the listing, the drop, then the report");
    assert!(tool_names(&bodies[0]).contains(&"context_edit".to_owned()), "the round offers the model its own trimming tool: {:?}", tool_names(&bodies[0]));
    assert_eq!(called_tools(&bodies[3]), vec!["read", "read", "context_edit"], "the call that drops carries every step");
    assert_eq!(called_tools(&bodies[4]), vec!["context_edit", "context_edit"], "the next request carries neither read's step");
    let before = texts_of(&bodies[3]);
    assert_eq!(before.len(), 8, "{before:?}");
    assert!(before[3].starts_with("def add") && before[5].starts_with(NOTES.trim()), "the call that drops still carries both reads: {before:?}");
    assert!(before[7].starts_with(sandbar_agent::trim::LISTING_LEAD) && before[7].contains(&format!("{} · tool result · def add", named[0])) && before[7].contains(&format!("{} · tool result · notes of the round", named[1])), "the listing priced the two reads:\n{}", before[7]);
    let after = texts_of(&bodies[4]);
    assert_eq!(after.len(), 6, "the next request lacks the two results and the two steps that called for them, nothing else: {after:?}");
    assert_eq!(after[..4], [before[0].clone(), before[1].clone(), before[6].clone(), before[7].clone()][..], "the system prompt, the brief, the listing's step and the listing stay, in order");
    assert!(after[5].starts_with("Dropped 2 entries from your context from your next call on") && after[5].contains(&format!("`{}`", named[0])) && after[5].contains(&format!("`{}`", named[1])), "the drop's answer names them: {}", after[5]);
    assert!(after.iter().all(|text| !text.contains("tool result trimmed")), "the floor stubbed nothing: {after:?}");
    let trims = trim_entries(&out.transcript).await;
    assert_eq!(trims.len(), 1, "one record on the transcript: {trims:?}");
    assert_eq!(trims[0].ground, sandbar_agent::trim::Ground::SelfTrim);
    assert_eq!(trims[0].ids.len(), 4, "the two named, with the steps that called for them: {}", trims[0].line());
    assert!(named.iter().all(|id| trims[0].ids.contains(id)), "the record carries the ids dropped: {}", trims[0].line());
    assert_eq!(trims[0].reason, reason);
    assert!(trims[0].before > trims[0].after && trims[0].line().starts_with("context trimmed by the model:"), "{}", trims[0].line());
    assert_eq!(out.report["trims"], json!({"count": 1, "grounds": ["self"]}), "the report counts one self trim: {}", out.report);
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    let calls = rows.iter().filter(|r| r.role == "assistant").filter_map(|r| r.tool_calls.as_ref().and_then(Value::as_array)).flatten().collect::<Vec<&Value>>();
    let read = calls.iter().find(|c| c["name"] == "read" && c["result"].as_str().is_some_and(|r| r.starts_with("def add"))).expect("the transcript keeps the dropped read and its result");
    assert!(read["result"].as_str().unwrap().starts_with("def add(a, b):"), "{read:?}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_that_never_calls_the_tool_is_as_before() {
    let notes = format!("{NOTES}{}", "a line of notes\n".repeat(200));
    let f = fixture_with_file("task-agent-self-trim-never", "261214-nevR", Some(("notes.txt", &notes)));
    let script = vec![
        sse_text("reading the notes") + &sse_tool("read-0", "read", json!({"path": "notes.txt"})) + "data: [DONE]\n\n",
        sse_text("reading the other file") + &sse_tool("read-1", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n",
        report_body("blocked", "read the notes and stopped"),
    ];
    let (url, st) = scripted_gateway(script).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let (out, _usage) = tokio::time::timeout(Duration::from_secs(60), run_with_token(&ctx, &f.input, &ctx.gateway)).await.expect("the round ends");
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let bodies = st.bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 3);
    assert!(tool_names(&bodies[0]).contains(&"context_edit".to_owned()), "the only difference: the tool is offered: {:?}", tool_names(&bodies[0]));
    assert_eq!(called_tools(&bodies[2]), vec!["read", "read"], "and never called");
    let last = texts_of(&bodies[2]);
    assert_eq!(last, ["You are a test role.".to_owned(), message_text(&bodies[2]["messages"][1]), "reading the notes".to_owned(), notes.clone(), "reading the other file".to_owned(), "def add(a, b):\n    return a + b\n".to_owned()], "the request is the conversation, whole and in order");
    assert!(last[1].contains("Ticket spec:\nChange calc.py."), "the brief follows the system prompt");
    assert!(trim_entries(&out.transcript).await.is_empty(), "no trim record");
    assert_eq!(out.report["trims"], json!({"count": 0, "grounds": []}), "{}", out.report);
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    assert!(!rows.iter().any(|r| r.text.contains("trimmed")), "nothing was trimmed: {rows:?}");
    let _ = std::fs::remove_dir_all(f.d);

    use sandbar_agent::tools::{CommandEnv, HOST_SHELL, JobBashTool, rpi_bash_tool};
    let f = fixture("task-agent-self-trim-never-job", "261214-nevJ");
    let (go, job_out) = (f.d.join("job-go"), f.d.join("job-out"));
    let lines = (0..40).map(|_| "o".repeat(200)).collect::<Vec<_>>().join("\n");
    let command = format!("until [ -e '{}' ] || [ $SECONDS -ge 120 ]; do sleep 0.1; done; cat '{}'", go.display(), job_out.display());
    let mut script = vec![
        sse_tool("call-1", "bash", json!({"command": command})) + "data: [DONE]\n\n",
        sse_text_done("Started; I will wait to be told.") + "data: [DONE]\n\n",
    ];
    for i in 0..22 {
        script.push(sse_tool(&format!("read-{i}"), "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n");
    }
    script.push(report_body("blocked", "ran the job, read the file and stopped"));
    let (url, st) = scripted_gateway(script).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.agent_timeout = Some(120);
    let issued = ctx.gateway.issue(&input.task, &input.project, 60).await.unwrap();
    let let_go = tokio::spawn({
        let calls = st.calls.clone();
        let lines = lines.clone();
        async move {
            for _ in 0..3000 {
                if calls.load(Ordering::SeqCst) >= 2 {
                    std::fs::write(&job_out, &lines).unwrap();
                    let _ = std::fs::write(&go, "");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    });
    let cwd = f.wt.clone();
    let out = tokio::time::timeout(Duration::from_secs(90), run_round_with_tools(&ctx, &input, &issued.token, 1, None, move |jobs: &Arc<sandbar_agent::jobs::Jobs>| {
        let env = CommandEnv { shell: PathBuf::from(HOST_SHELL), env: None, cwd: cwd.clone() };
        vec![Arc::new(JobBashTool { inner: rpi_bash_tool(&env, 60.0), jobs: jobs.clone(), command_env: env, timeout_s: 60.0 })]
    }))
    .await
    .expect("the round ends once the job's exit was answered")
    .unwrap();
    let_go.await.unwrap();
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let bodies = st.bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 25, "a bash call, a wait, twenty-two reads, then the report");
    let calls = called_tools(&bodies[24]);
    assert_eq!((calls.len(), calls[0].as_str(), calls[1..].iter().all(|name| name == "read")), (23, "bash", true), "the bash call, twenty-two reads and never context_edit: {calls:?}");
    let last = texts_of(&bodies[24]);
    assert_eq!(last.len(), 50, "{last:?}");
    assert_eq!(last[3], "job 1 started · still running · 0 lines so far", "the start line stays: {}", last[3]);
    assert_eq!(last[5], format!("job 1 finished · exit 0 · last 40 lines:\n{lines}"), "the exit is whole, twenty-two calls back: a round that never called the tool sends what it sent, and the floor does not count the exit as old");
    assert!(last.iter().all(|text| !text.contains("tool result trimmed")), "the floor stubbed nothing: {:?}", &last[2..8]);
    assert!(trim_entries(&out.transcript).await.is_empty(), "no trim record");
    assert_eq!(out.report["trims"], json!({"count": 0, "grounds": []}), "{}", out.report);
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    assert!(!rows.iter().any(|r| r.text.contains("trimmed")), "nothing was trimmed: {rows:?}");
    let _ = std::fs::remove_dir_all(f.d);
}
