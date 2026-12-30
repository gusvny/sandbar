fn detached_spinner_command(pid_file: &Path, then: &str) -> String {
    format!("set -m; (i=0; while [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done) & echo $! > '{}'; {then}", pid_file.display())
}

struct Spinner(u32);

impl Drop for Spinner {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.0 as libc::pid_t, libc::SIGKILL);
            libc::kill(-(self.0 as libc::pid_t), libc::SIGKILL);
        }
    }
}

fn signal_answer() -> Option<i32> {
    use std::os::unix::process::CommandExt as _;
    static ANSWER: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();
    *ANSWER.get_or_init(|| {
        let mut child = std::process::Command::new("/bin/bash").args(["-c", "sleep 5"]).process_group(0).spawn().expect("bash runs");
        let pid = child.id() as libc::pid_t;
        let group = unsafe { libc::kill(-pid, libc::SIGKILL) } == 0;
        let direct = unsafe { libc::kill(pid, libc::SIGKILL) } == 0;
        let answer = if group || direct { None } else { std::io::Error::last_os_error().raw_os_error() };
        if answer.is_none() {
            let _ = child.wait();
        }
        answer
    })
}

fn gone_within(pid: u32) -> bool {
    for _ in 0..200 {
        if sandbar_agent::sweep::processes().iter().all(|p| p.pid != pid || p.zombie) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

async fn a_round_that_started_a_detached_spinner(tag: &str, task: &str, then: impl FnOnce(&Path) -> String, after: Vec<String>, agent_timeout: Option<u64>, stall_s: u64) -> (RoundOut, u32, PathBuf, Spinner) {
    use sandbar_agent::tools::{CommandEnv, HOST_SHELL, JobBashTool, rpi_bash_tool};
    let f = fixture(tag, task);
    let run_dir = PathBuf::from(&f.input.run_dir);
    let pid_file = f.d.join("spinner.pid");
    let command = detached_spinner_command(&pid_file, &then(&run_dir));
    let mut script = vec![sse_tool("call-1", "bash", json!({"command": command})) + "data: [DONE]\n\n"];
    script.extend(after);
    let (url, _st) = scripted_gateway(script).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input.clone();
    input.agent_timeout = agent_timeout;
    input.agent_stall_s = stall_s;
    let issued = ctx.gateway.issue(&input.task, &input.project, 60).await.unwrap();
    let cwd = f.wt.clone();
    let out = tokio::time::timeout(
        Duration::from_secs(90),
        run_round_with_tools(&ctx, &input, &issued.token, 1, None, move |jobs: &Arc<sandbar_agent::jobs::Jobs>| {
            let env = CommandEnv { shell: PathBuf::from(HOST_SHELL), env: None, cwd: cwd.clone() };
            vec![Arc::new(JobBashTool { inner: rpi_bash_tool(&env, 60.0), jobs: jobs.clone(), command_env: env, timeout_s: 60.0 })]
        }),
    )
    .await
    .expect("the round ends")
    .unwrap();
    let pid: u32 = std::fs::read_to_string(&pid_file).unwrap_or_else(|e| panic!("the command wrote its spinner's pid in {}: {e}", pid_file.display())).trim().parse().expect("a pid");
    (out, pid, run_dir, Spinner(pid))
}

fn assert_nothing_of_the_spinner_is_left(out: &RoundOut, pid: u32) {
    let stopped = &out.report["processes_stopped"];
    assert!(stopped["found"].as_u64().is_some_and(|found| found >= 1), "the round's record counts what the sweep found: {stopped}");
    let spinner = stopped["processes"]
        .as_array()
        .and_then(|processes| processes.iter().find(|p| p["pid"].as_u64() == Some(pid as u64)))
        .unwrap_or_else(|| panic!("the spinner itself is in the record: {stopped}"));
    assert_ne!(spinner["kill"], json!("none"), "the sweep sent SIGKILL to the spinner the round started: {stopped}");
    let stopped_rows = stopped["processes"].as_array().map(|processes| processes.iter().filter(|p| p["stopped"] == json!(true)).count()).unwrap_or(0);
    assert_eq!(stopped["count"].as_u64(), Some(stopped_rows as u64), "the record's count is the number of processes it says it stopped: {stopped}");
    if signal_answer().is_none() || spinner["stopped"] == json!(true) {
        assert_eq!(spinner["stopped"], json!(true), "the record says the spinner was stopped: {stopped}");
        assert!(stopped["count"].as_u64().is_some_and(|count| count >= 1), "the round's record counts what the sweep stopped: {stopped}");
        assert!(
            stopped["commands"].as_array().is_some_and(|commands| commands.iter().any(|c| c.as_str().is_some_and(|s| s.contains("while")))),
            "the round's record names the command lines the sweep stopped: {stopped}"
        );
        assert!(gone_within(pid), "the spinner the round started is gone: pid {pid}");
    } else {
        assert_eq!(spinner["kill"], json!("refused"), "the environment refused the sweep's kill; the sweep did not skip it: {stopped}");
        assert_eq!(spinner["errno"], json!(signal_answer().expect("the probe was refused")), "the refusal is the one this environment gives every signal: {stopped}");
        assert_eq!(spinner["stopped"], json!(false), "a spinner the environment refused to stop is not recorded as stopped: {stopped}");
        eprintln!("note: this environment refuses to signal its children (errno {:?}); the sweep sent SIGKILL to the spinner and the kernel refused it, so the spinner could not be gone here", signal_answer());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_that_ends_normally_leaves_nothing_of_the_detached_processes_it_started() {
    let (out, pid, run_dir, _spinner) = a_round_that_started_a_detached_spinner("task-agent-sweep-done", "261211-swp1", |_| "true".to_owned(), vec![report_body("done", "started a spinner and reported")], Some(60), 60).await;
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_nothing_of_the_spinner_is_left(&out, pid);
    let record: Value = serde_json::from_str(&std::fs::read_to_string(run_dir.join("state/agent-1-control/processes-stopped.json")).unwrap()).unwrap();
    assert!(record["found"].as_u64().is_some_and(|found| found >= 1), "{record}");
    assert!(record["processes"].as_array().is_some_and(|p| p.iter().any(|p| p["pid"].as_u64() == Some(pid as u64))), "the file under the round's control directory names the spinner: {record}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_that_times_out_leaves_nothing_of_the_detached_processes_it_started() {
    let (out, pid, _run_dir, _spinner) = a_round_that_started_a_detached_spinner("task-agent-sweep-timeout", "261211-swp2", |_| "sleep 60".to_owned(), vec![sse_text_done("waiting")], Some(6), 60).await;
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert_eq!(out.report["wait_reason"], "agent round timed out after 6 s", "{:?}", out.report);
    assert_nothing_of_the_spinner_is_left(&out, pid);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_a_person_stops_leaves_nothing_of_the_detached_processes_it_started() {
    let (out, pid, _run_dir, _spinner) = a_round_that_started_a_detached_spinner(
        "task-agent-sweep-stop",
        "261211-swp3",
        |run_dir| format!("printf stopped > '{}'; sleep 60", run_dir.join("stop").display()),
        vec![sse_text_done("waiting")],
        Some(120),
        120,
    )
    .await;
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert_eq!(out.report["wait_reason"], "stopped by a person", "{:?}", out.report);
    assert_nothing_of_the_spinner_is_left(&out, pid);
}
