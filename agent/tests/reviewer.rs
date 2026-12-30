//! The reviewer tests: the review round in process (read-only profile, fake provider, findings,
//! rework answers), moved with the round from `control/src/reviewer.rs`.
//!
//! They are an integration test because they run against the control plane's real store and
//! gateway client; the crate under test and the control plane are two ordinary dependencies
//! here, so a round's `Ctx` is built from control's own `Store` and `Gateway`.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

use rpi_harness::session::types::Entry;

use sandbar_agent::reviewer::{report_schema, run_round_for_test, run_round_for_test_with_tools};
use sandbar_agent::services::Ctx;
use sandbar_agent::types::{RepoTarget, ReviewIn, ReviewVerification};
use sandbar_agent::sandbox::sandbox_exec_available;
use sandbar_agent::tools::{CommandEnv, HOST_SHELL, JobBashTool, rpi_bash_tool};




use sandbar_ctl::gateway::Gateway;
use sandbar_ctl::store::Store;
use sandbar_ctl::test_dir;
use sandbar_ctl::worktrees;

include!("common/wait.rs");


fn git_ok(dir: &Path, args: &[&str]) -> String {
    sandbar_agent::git::git(dir, args).unwrap()
}

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let p = root.join(path);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, text).unwrap();
    }
}

fn host_bash(cwd: PathBuf, timeout_s: f64) -> Box<dyn FnOnce(&Arc<sandbar_agent::jobs::Jobs>) -> Vec<Arc<dyn rpi_agent::AgentTool>> + Send + 'static> {
    Box::new(move |jobs| {
        let env = CommandEnv { shell: PathBuf::from(HOST_SHELL), env: None, cwd: cwd.clone() };
        vec![Arc::new(JobBashTool { inner: rpi_bash_tool(&env, timeout_s), jobs: jobs.clone(), command_env: env, timeout_s }) as Arc<dyn rpi_agent::AgentTool>]
    })
}

async fn tool_results(out: &sandbar_agent::reviewer::ReviewRoundOut) -> Vec<(String, String)> {
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    rows.iter()
        .filter_map(|r| r.tool_calls.as_ref().and_then(Value::as_array).cloned())
        .flatten()
        .filter_map(|c| {
            let name = c.get("name").and_then(Value::as_str)?.to_owned();
            let result = c.get("result").and_then(Value::as_str)?.to_owned();
            Some((name, result))
        })
        .collect()
}

struct Fixture {
    d: PathBuf,
    ctx: Ctx<Store, Gateway>,
    input: ReviewIn,
    wt: PathBuf,
    head: String,
    task: String,
}

fn fixture(tag: &str, task: &str) -> Fixture {
    fixture_with(
        tag,
        task,
        &[("calc.py", "def add(a, b):\n    return a + b\n")],
        &[("calc.py", "def add(a, b):\n    return a + b  # changed\n")],
        "Change calc.py.",
    )
}

fn fixture_with(tag: &str, task: &str, base_files: &[(&str, &str)], changed_files: &[(&str, &str)], spec: &str) -> Fixture {
    fixture_changing(tag, task, base_files, changed_files, &[], spec)
}

fn fixture_changing(tag: &str, task: &str, base_files: &[(&str, &str)], changed_files: &[(&str, &str)], removed: &[&str], spec: &str) -> Fixture {
    let d = test_dir(tag);
    let ws = d.join("ws");
    let main = ws.join("app");
    std::fs::create_dir_all(&main).unwrap();
    git_ok(&main, &["init", "-q", "-b", "main"]);
    write_files(&main, base_files);
    git_ok(&main, &["add", "-A"]);
    git_ok(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
    let base = git_ok(&main, &["rev-parse", "HEAD"]);
    let run_dir = ws.join(".sandbar/runs").join(task).join("run");
    std::fs::create_dir_all(&run_dir).unwrap();
    let wt = sandbar_agent::types::task_worktree_dir(run_dir.parent().unwrap(), task, "app");
    worktrees::create(&main, &wt, &base).unwrap();
    // The task changed calc.py and the control plane committed it; the review sees the
    // path list from the base, not the diff.
    write_files(&wt, changed_files);
    for path in removed {
        std::fs::remove_file(wt.join(path)).unwrap();
    }
    git_ok(&wt, &["add", "-A"]);
    git_ok(&wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "ticket: change the files"]);
    let head = git_ok(&wt, &["rev-parse", "HEAD"]);
    let store = Store::open(&d.join("home")).unwrap();
    let ctx = Ctx { store, gateway: Gateway::new("http://127.0.0.1:1"), data_dir: d.join("home") };
    let repo = RepoTarget {
        id: "app".into(),
        branch: "main".into(),
        mode: "fast-forward".into(),
        base_commit: base,
        worktree: wt.to_string_lossy().into_owned(),
    };
    let input = ReviewIn {
        task: task.into(),
        project: "demo".into(),
        round: 1,
        timeout_s: Some(30),
        stall_s: sandbar_agent::types::DEFAULT_REVIEW_STALL_S,
        token_budget: sandbar_agent::types::DEFAULT_REVIEW_TOKEN_BUDGET,
        turn_budget: sandbar_agent::types::DEFAULT_REVIEW_TURN_BUDGET,
        worktrees: vec![repo.clone()],
        repos: vec![repo],
        spec: spec.into(),
        verifications: vec![ReviewVerification { item: "control-tests".into(), verdict: "green".into(), duration_s: 1.5 }],
        layout: String::new(),
        role: "reviewer".into(),
        role_prompt: "You are the reviewer test role.".into(),
        model: "deepseek-v4-flash".into(),
        fallback: Vec::new(),
        thinking: "medium".into(),
        permission: "read-only".into(),
        run_dir: run_dir.to_string_lossy().into_owned(),
        continuation: None,
        retry_note: None,
        conflict_resolution: None,
    };
    Fixture { d, ctx, input, wt, head, task: task.into() }
}

#[derive(Clone)]
struct Fake {
    calls: Arc<AtomicUsize>,
    findings: Value,
    notes: Value,
    status: String,
    no_report: bool,
    delay: Duration,
    bodies: Arc<StdMutex<Vec<Value>>>,
    /// When set, each chat call answers with this SSE body instead of the fixed script.
    script: Option<Arc<Vec<String>>>,
    /// When set, the first chat call writes the stop marker there: a stop a person made
    /// while this review round was running.
    stop_at: Option<PathBuf>,
    refusals: Arc<Vec<(u16, String)>>,
}

async fn fake_chat(State(st): State<Fake>, Json(body): Json<Value>) -> Response {
    st.bodies.lock().unwrap().push(body);
    if let Some(p) = &st.stop_at {
        std::fs::write(p, "stopped by a person").unwrap();
    }
    let n = st.calls.fetch_add(1, Ordering::SeqCst);
    if let Some((status, message)) = st.refusals.get(n) {
        return (axum::http::StatusCode::from_u16(*status).unwrap(), message.clone()).into_response();
    }
    if let Some(script) = &st.script {
        let body = script.get(n).or_else(|| script.last()).cloned().unwrap_or_default();
        return ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response();
    }
    if n == 0 && !st.no_report {
        if !st.delay.is_zero() {
            tokio::time::sleep(st.delay).await;
        }
        let args = json!({
            "status": st.status,
            "summary": "Reviewed the change against the spec",
            "findings": st.findings,
            "notes": st.notes,
        });
        let tool = json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": "call-1",
            "function": {"name": "review_report", "arguments": args.to_string()}
        }]}, "finish_reason": "tool_calls"}]});
        return ([(header::CONTENT_TYPE, "text/event-stream")], format!("data: {tool}\n\ndata: [DONE]\n\n")).into_response();
    }
    let text = json!({"choices": [{"delta": {"content": "I could not finish the review."}, "finish_reason": "stop"}]});
    ([(header::CONTENT_TYPE, "text/event-stream")], format!("data: {text}\n\ndata: [DONE]\n\n")).into_response()
}

async fn fake_gateway(findings: Value, notes: Value, status: &str, no_report: bool, delay: Duration) -> (String, Arc<StdMutex<Vec<Value>>>) {
    fake_gateway_with_stop(findings, notes, status, no_report, delay, None).await
}

/// A fake gateway whose first chat call writes a stop marker, so a test can stop a review
/// after it has begun (a marker written before the round starts belongs to no round).
async fn fake_gateway_with_stop(findings: Value, notes: Value, status: &str, no_report: bool, delay: Duration, stop_at: Option<PathBuf>) -> (String, Arc<StdMutex<Vec<Value>>>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies = Arc::new(StdMutex::new(Vec::new()));
    let app = Router::new().route("/v1/chat/completions", post(fake_chat)).with_state(Fake {
        calls: Arc::new(AtomicUsize::new(0)),
        findings,
        notes,
        status: status.into(),
        no_report,
        delay,
        bodies: bodies.clone(),
        script: None,
        stop_at,
        refusals: Arc::new(Vec::new()),
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    (format!("http://{addr}"), bodies)
}

async fn scripted_gateway(script: Vec<String>) -> (String, Arc<AtomicUsize>) {
    let (url, calls, _) = scripted_gateway_recording(script).await;
    (url, calls)
}

/// A scripted gateway that also hands back what each chat call was given.
async fn scripted_gateway_recording(script: Vec<String>) -> (String, Arc<AtomicUsize>, Arc<StdMutex<Vec<Value>>>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(StdMutex::new(Vec::new()));
    let app = Router::new().route("/v1/chat/completions", post(fake_chat)).with_state(Fake {
        calls: calls.clone(),
        findings: json!([]),
        notes: json!([]),
        status: "done".into(),
        no_report: false,
        delay: Duration::ZERO,
        bodies: bodies.clone(),
        script: Some(Arc::new(script)),
        stop_at: None,
        refusals: Arc::new(Vec::new()),
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    (format!("http://{addr}"), calls, bodies)
}

async fn refusing_gateway(script: Vec<String>, refusals: Vec<(u16, String)>) -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let bodies = Arc::new(StdMutex::new(Vec::new()));
    let app = Router::new().route("/v1/chat/completions", post(fake_chat)).with_state(Fake {
        calls: calls.clone(),
        findings: json!([]),
        notes: json!([]),
        status: "done".into(),
        no_report: false,
        delay: Duration::ZERO,
        bodies,
        script: Some(Arc::new(script)),
        stop_at: None,
        refusals: Arc::new(refusals),
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    (format!("http://{addr}"), calls)
}

fn sse_text(text: &str) -> String {
    let frame = json!({"choices": [{"delta": {"content": text}, "finish_reason": null}]});
    format!("data: {frame}\n\n")
}

/// A final text frame with measured usage, the way the gateway reports tokens.
fn sse_text_usage(text: &str, prompt: u64, completion: u64) -> String {
    let frame = json!({
        "choices": [{"delta": {"content": text}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion},
    });
    format!("data: {frame}\n\ndata: [DONE]\n\n")
}

fn sse_tool(id: &str, name: &str, args: Value) -> String {
    let frame = json!({"choices": [{"delta": {"tool_calls": [{
        "index": 0, "id": id,
        "function": {"name": name, "arguments": args.to_string()}
    }]}, "finish_reason": "tool_calls"}]});
    format!("data: {frame}\n\n")
}

/// A text frame, then a tool call carrying measured usage the way the gateway reports it: the
/// reviewer keeps working after this call, so a review past its notice threshold runs on.
fn sse_text_usage_tool(text: &str, prompt: u64, completion: u64, id: &str, name: &str, args: Value) -> String {
    let first = json!({"choices": [{"delta": {"content": text}, "finish_reason": null}]});
    let last = json!({
        "choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": id,
            "function": {"name": name, "arguments": args.to_string()}
        }]}, "finish_reason": "tool_calls"}],
        "usage": {"prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion},
    });
    format!("data: {first}\n\ndata: {last}\n\ndata: [DONE]\n\n")
}

#[test]
fn the_review_profile_allows_writes_only_in_its_state_and_never_in_a_worktree() {
    let worktree = Path::new("/runs/t1/app");
    let state = Path::new("/runs/t1/run/state/review-1");
    let p = sandbar_agent::sandbox::review_sandbox_profile(state);
    assert!(p.contains("(deny default)"), "{p}");
    assert!(p.contains("(allow file-read*)"), "reads everywhere are allowed: {p}");
    assert!(p.contains(&format!("(subpath \"{}\")", state.display())), "the review state (TMPDIR) is writable: {p}");
    assert!(!p.contains(&format!("(subpath \"{}\")", worktree.display())), "the worktree is not writable: {p}");
    assert!(!p.contains("(subpath \"/Users"), "the user's home is not writable: {p}");
    assert!(p.contains("(literal \"/dev/null\")"), "{p}");
    assert_eq!(p, sandbar_agent::sandbox::review_sandbox_profile(state));
}

#[test]
fn the_review_round_trip_writes_scratch_in_state_and_denies_the_worktree_and_outside() {
    if !sandbox_exec_available() {
        eprintln!("sandbox-exec is unavailable on this host; skipping the review round-trip test");
        return;
    }
    let dir = test_dir("review-sandbox-roundtrip");
    let worktree = dir.join("worktree");
    let state = dir.join("state");
    let outside = dir.join("outside");
    for p in [&worktree, &state, &outside] {
        std::fs::create_dir_all(p).unwrap();
    }
    let state = std::fs::canonicalize(&state).unwrap();
    let profile = dir.join("policy.sb");
    std::fs::write(&profile, sandbar_agent::sandbox::review_sandbox_profile(&state)).unwrap();

    let scratch = state.join("tmp").join("scratch");
    std::fs::create_dir_all(scratch.parent().unwrap()).unwrap();
    let allowed = std::process::Command::new(sandbar_agent::sandbox::SANDBOX_EXEC)
        .args(["-f", profile.to_str().unwrap(), "/bin/bash", "-c", &format!("printf scratch > {}", scratch.display())])
        .current_dir(&worktree)
        .status()
        .unwrap();
    assert!(allowed.success(), "a write in the review state (TMPDIR) succeeds");
    assert_eq!(std::fs::read_to_string(&scratch).unwrap(), "scratch");

    let copied = state.join("experiment").join("app").join("calc.py");
    std::fs::create_dir_all(copied.parent().unwrap()).unwrap();
    let allowed_copy = std::process::Command::new(sandbar_agent::sandbox::SANDBOX_EXEC)
        .args(["-f", profile.to_str().unwrap(), "/bin/bash", "-c", &format!("printf edited > {}", copied.display())])
        .current_dir(&worktree)
        .status()
        .unwrap();
    assert!(allowed_copy.success(), "an experiment copy under the review state is writable");
    assert_eq!(std::fs::read_to_string(&copied).unwrap(), "edited");

    let worktree_file = worktree.join("denied.txt");
    let denied_worktree = std::process::Command::new(sandbar_agent::sandbox::SANDBOX_EXEC)
        .args(["-f", profile.to_str().unwrap(), "/bin/bash", "-c", &format!("printf worktree > {}", worktree_file.display())])
        .current_dir(&worktree)
        .status()
        .unwrap();
    assert!(!denied_worktree.success() || !worktree_file.exists(), "a write inside the reviewed worktree is denied");
    assert!(!worktree_file.exists());

    let outside_file = outside.join("denied.txt");
    let denied_outside = std::process::Command::new(sandbar_agent::sandbox::SANDBOX_EXEC)
        .args(["-f", profile.to_str().unwrap(), "/bin/bash", "-c", &format!("printf outside > {}", outside_file.display())])
        .current_dir(&worktree)
        .status()
        .unwrap();
    assert!(!denied_outside.success() || !outside_file.exists(), "a write outside the review state is denied");
    assert!(!outside_file.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_round_runs_the_tool_and_the_next_message_before_the_report_ends_it() {
    let f = fixture("reviewer-steps", "261202-rev4");
    let first = sse_text("Reading the change.") + &sse_tool("call-1", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n";
    let report = sse_tool("report", "review_report", json!({
        "status": "done", "summary": "read the whole change", "findings": [], "notes": [],
    })) + "data: [DONE]\n\n";
    let (url, calls) = scripted_gateway(vec![first, report]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget("the fake review ends", run_round_for_test(&ctx, &f.input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(out.report["summary"], "read the whole change");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "the model is called again after the tool result");
    assert_eq!(out.turns, 2, "the review counts both model turns");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_whose_provider_throttled_once_records_the_wait_and_its_figures_carry_it() {
    let f = fixture("reviewer-waits", "261205-rv1w");
    let report = sse_tool("report", "review_report", json!({
        "status": "done", "summary": "read the whole change once the provider let me", "findings": [], "notes": [],
    })) + "data: [DONE]\n\n";
    let quota = r#"{"error":{"code":"1308","message":"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18"}}"#.to_owned();
    let (url, calls) = refusing_gateway(vec![report], vec![(429, quota)]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget("the throttled review ends", run_round_for_test(&ctx, &f.input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "the refusal, then the answer");
    let entries = sandbar_agent::history::transcript_entries(&out.transcript).await.unwrap();
    let waits: Vec<(usize, sandbar_agent::waits::Wait)> = entries.iter().enumerate().filter_map(|(i, entry)| {
        let Entry::Custom(custom) = entry else { return None };
        (custom.custom_type == sandbar_agent::transcript::WAIT_ENTRY_TYPE).then(|| (i, serde_json::from_value(custom.data.clone().unwrap_or_default()).unwrap()))
    }).collect();
    assert_eq!(waits.len(), 1, "one entry for the one wait: {waits:?}");
    let (at, only) = waits[0].clone();
    assert_eq!((only.kind, only.attempt, only.answered_to.as_str()), (sandbar_agent::waits::WaitKind::ThrottleWait, 1, "http 429"));
    assert!(only.waited_s >= 2.0 && only.waited_s < 4.0, "the harness's first backoff, 2 s and a moment: {only:?}");
    let Entry::Message(own) = &entries[at + 1] else { panic!("the call's own entry follows the wait: {:?}", entries[at + 1]) };
    assert!(matches!(own.message, rpi_agent::AgentMessage::Assistant(_)), "{:?}", own.message);
    assert_eq!((out.waits.throttle_waits, out.waits.retries, out.waits.transport_fallbacks), (1, 0, 0));
    assert!((out.waits.total_s - only.waited_s).abs() < 0.002, "{}", out.waits.total_s);
    let _ = std::fs::remove_dir_all(f.d);
}

/// A command that outlives its call is a job in a review too, and the reviewer never waits
/// on it: the bash call returns "job 1 started" at the wait, the reviewer says it will wait
/// to be told, the review stays open while the job runs, the exit is its next input, and the
/// report follows it. The bash tool is the real wrapper, started unsandboxed here (the
/// host's sandbox may not apply inside a test).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_never_waits_on_a_command_its_job_exit_is_the_next_input_and_the_report_follows() {
    use sandbar_agent::tools::{CommandEnv, HOST_SHELL, JobBashTool, rpi_bash_tool};
    let f = fixture("reviewer-job", "261203-j0bV");
    // The command ends when the test lets it (the file `go`), not after a timed sleep that a
    // loaded machine could see end before the reviewer's second request came in.
    let go = f.d.join("job-go");
    let command = format!("until [ -e '{}' ] || [ $SECONDS -ge 120 ]; do sleep 0.1; done; echo done", go.display());
    let bash = sse_tool("call-1", "bash", json!({"command": command})) + "data: [DONE]\n\n";
    let waiting = sse_text_usage("Reading while the command runs; I will wait to be told.", 100, 5);
    let report = sse_tool("report", "review_report", json!({
        "status": "done", "summary": "read the whole change once the command ended", "findings": [], "notes": [],
    })) + "data: [DONE]\n\n";
    let (url, calls, bodies) = scripted_gateway_recording(vec![bash, waiting, report]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let cwd = f.wt.clone();
    let started = std::time::Instant::now();
    // The job is let end only once the reviewer's second request is in (the bash call
    // returned at the wait and the reviewer answered): the reviewer was not held.
    let go_at = Arc::new(StdMutex::new(None::<std::time::Instant>));
    let let_go = tokio::spawn({
        let calls = calls.clone();
        let go_at = go_at.clone();
        async move {
            // Bounded: a review that never reaches its second request fails on its own below.
            wait_until("the reviewer's second request came in", || {
                if calls.load(Ordering::SeqCst) >= 2 {
                    *go_at.lock().unwrap() = Some(std::time::Instant::now());
                    let _ = std::fs::write(&go, "");
                    return true;
                }
                false
            })
            .await;
        }
    });
    let out = within_budget("the fake review ends once the job's exit was answered", run_round_for_test_with_tools(&ctx, &f.input, "test-token", 1, move |jobs: &Arc<sandbar_agent::jobs::Jobs>| {
        let env = CommandEnv { shell: PathBuf::from(HOST_SHELL), env: None, cwd: cwd.clone() };
        vec![Arc::new(JobBashTool { inner: rpi_bash_tool(&env, 30.0), jobs: jobs.clone(), command_env: env, timeout_s: 30.0 })]
    }))
    .await
    .unwrap();
    let_go.await.unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(out.report["summary"], "read the whole change once the command ended");
    let go_at = go_at.lock().unwrap().expect("the reviewer's second request came in");
    assert!(started.elapsed() >= go_at - started, "the review stayed open for the job: {:?}", started.elapsed());
    assert_eq!(calls.load(Ordering::SeqCst), 3, "the tool round, the wait, and the answer after the exit");
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 3);
    let after_exit = bodies[2]["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap_or_default().to_owned();
    assert!(after_exit.starts_with("job 1 finished · exit 0 · last 1 line:\ndone"), "the exit is the reviewer's next input after its own message: {after_exit}");
    assert!(!bodies[1].to_string().contains("job 1 finished"), "the reviewer was not held for the exit: it answered first");
    assert!(bodies[1].to_string().contains("job 1 started"), "the tool result was the job line: {}", bodies[1]);
    let records = sandbar_agent::jobs::read_table(&PathBuf::from(&f.input.run_dir).join("state").join("review-1-control").join("jobs"));
    assert_eq!((records.len(), records[0].id, records[0].status.as_str(), records[0].exit_code), (1, 1, "finished", Some(0)));
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    let assistant = rows.iter().find(|r| r.role == "assistant").expect("the assistant turn is in the transcript");
    let tool_calls = assistant.tool_calls.as_ref().and_then(Value::as_array).expect("tool calls");
    assert_eq!(tool_calls[0]["name"], "bash", "{tool_calls:?}");
    assert!(tool_calls[0]["result"].as_str().unwrap().starts_with("job 1 started · still running · 0 lines so far"), "{tool_calls:?}");
    assert_eq!(tool_calls[1]["name"], "job 1", "the job's row stands on the turn that started it: {tool_calls:?}");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.head, "the reviewer wrote nothing");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fake_review_round_writes_a_transcript_reports_findings_through_the_tool_and_indexes_review() {
    let f = fixture("reviewer-round", "261202-rev1");
    let finding = json!({
        "blocking": true,
        "file": "calc.py",
        "line": 2,
        "title": "the change is not covered by a test",
        "detail": "calc.py changed but no test exercises the new branch.",
        "spec_quote": "Change calc.py.",
        "reproduction": "read calc.py"
    });
    let (url, bodies) = fake_gateway(json!([finding]), json!([]), "done", false, Duration::ZERO).await;
    let data_dir = f.ctx.data_dir.clone();
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget("the fake review ends", run_round_for_test(&ctx, &f.input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(out.findings.len(), 1, "{:?}", out.findings);
    assert!(out.findings[0].blocking);
    assert_eq!(out.findings[0].file, "calc.py");
    assert_eq!(out.findings[0].line, 2);
    assert_eq!(out.findings[0].title, "the change is not covered by a test");
    assert_eq!(out.report["summary"], "Reviewed the change against the spec");
    assert_eq!(out.session, sandbar_agent::transcript::task_round_transcript_path(&data_dir, &f.task, "review", 1).to_string_lossy());
    assert!(out.transcript.is_file(), "the rpi-harness transcript exists");

    let text = std::fs::read_to_string(&out.transcript).unwrap();
    assert!(text.lines().next().unwrap().contains("\"kind\":\"header\""), "rpi-harness wrote its JSONL header: {text}");
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    let user = rows.iter().find(|r| r.role == "user").expect("the reviewer prompt is in the transcript");
    assert!(user.text.contains("The task's spec:\nChange calc.py."), "{user:?}");
    assert!(user.text.contains("Changed files per repository") && user.text.contains("app: calc.py"), "{user:?}");
    assert!(user.text.contains("control-tests: green"), "{user:?}");
    assert!(user.text.contains(&f.wt.to_string_lossy().to_string()), "the worktree path is in the prompt: {user:?}");
    let assistant = rows.iter().find(|r| r.role == "assistant").expect("the assistant turn is in the transcript");
    let calls = assistant.tool_calls.as_ref().and_then(Value::as_array).expect("tool calls");
    assert!(calls.iter().any(|c| c["name"] == "review_report"), "{calls:?}");
    let system = bodies.lock().unwrap()[0]["messages"][0]["content"].as_str().unwrap_or_default().to_owned();
    assert!(system.contains("You are the reviewer test role."), "{system}");
    assert!(system.contains("You have 30 s for this review"), "{system}");

    let row = ctx.store.session(&format!("{}-review-1", f.task)).unwrap().expect("the review index row");
    assert_eq!(row.kind, "review");
    assert_eq!(row.path.as_deref(), Some(out.transcript.to_string_lossy().as_ref()));
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.head, "the reviewer wrote nothing");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reviewer_is_given_the_spec_and_the_names_of_the_changed_files_never_their_content_and_never_a_diff() {
    let spec = "Change calc.py.\n\nKeep the answer the same.";
    let marker = "changed-file-content-marker-7q9z: a line of a changed file, never a line of the prompt";
    let committed = format!("def add(a, b):\n    return a + b  # changed\n    # {marker}\n");
    let notes = format!("# Notes\n\n---\ntitle: notes\n\n{marker}\n");
    let f = fixture_changing(
        "reviewer-changed-files",
        "261213-rv1w",
        &[("calc.py", "def add(a, b):\n    return a - b\n"), ("gone.py", "print('gone')\n"), ("untouched.py", "same\n")],
        &[("calc.py", &committed), ("docs/说明 notes.md", &notes), ("blob.bin", "\u{0}PNG\u{1a}\n"), ("empty.txt", "")],
        &["gone.py"],
        spec,
    );
    let (url, _) = fake_gateway(json!([]), json!([]), "done", false, Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget("the fake review ends", run_round_for_test(&ctx, &f.input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    let user = rows.iter().find(|r| r.role == "user").expect("the reviewer prompt is in the transcript");
    let text = user.text.as_str();
    assert!(text.ends_with(&format!("The task's spec:\n{spec}")), "the spec is given as it is: {text}");
    assert!(
        text.contains(
            "Changed files per repository (paths only; no diff and no file content is in this prompt). Each file is in its \
             repository's read-only worktree above, at the commit under review"
        ),
        "the prompt says the changed files are in the read-only worktrees, not in the prompt: {text}"
    );
    assert!(text.contains(&f.wt.to_string_lossy().to_string()), "the worktree path is in the prompt: {text}");
    assert!(
        text.contains("worktree.\n- app: blob.bin, calc.py, docs/说明 notes.md, empty.txt, gone.py (deleted by this change)\n"),
        "the names, raw and whole, the deleted one among them and marked as deleted: {text}"
    );
    assert!(text.contains("Read the spec first, then the changed files; do not read the whole repository."), "{text}");
    assert!(!text.contains(marker), "no changed file's content is in the prompt: {text}");
    for absent in [
        "----- app/",
        "return a + b",
        "# Notes",
        "return a - b",
        "print('gone')",
        "untouched.py",
        "diff --git",
        "@@ -",
        "--- a/",
        "+++ b/",
        "index ",
    ] {
        assert!(
            !text.contains(absent),
            "no file content, no diff, nothing that was removed and nothing untouched is in the input: {absent:?} in {text}"
        );
    }
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.head, "the reviewer wrote nothing");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_round_reports_notes_separately_from_the_findings() {
    let f = fixture("reviewer-notes", "261202-rev5");
    let note = json!({
        "file": "calc.py",
        "line": 1,
        "title": "the commit body should name the gate",
        "detail": "A note never blocks.",
    });
    let (url, _) = fake_gateway(json!([]), json!([note]), "done", false, Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget("the fake review ends", run_round_for_test(&ctx, &f.input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert!(out.findings.is_empty(), "the note is not a finding: {:?}", out.findings);
    assert_eq!(out.notes.len(), 1);
    assert_eq!(out.notes[0].title, "the commit body should name the gate");
    let _ = std::fs::remove_dir_all(f.d);
}

#[test]
fn the_review_report_schema_keeps_blocking_findings_and_an_apart_notes_list() {
    let schema = report_schema();
    assert_eq!(schema["properties"]["findings"]["items"]["properties"]["blocking"]["type"], "boolean");
    assert_eq!(schema["properties"]["notes"]["type"], "array");
    assert!(
        schema["properties"]["notes"]["items"]["properties"].get("blocking").is_none(),
        "a note has no blocking flag: {schema}"
    );
    let reproduction = schema["properties"]["findings"]["items"]["properties"]["reproduction"]["description"].as_str().unwrap();
    assert!(reproduction.contains("experiment") && reproduction.contains("hypothesis"), "the finding says which a reproduction is: {reproduction}");
}

#[test]
fn the_reviewer_is_told_what_an_experiment_is_for_and_what_a_finding_must_carry() {
    let said = "I changed the test; the red is the test's, not the product's";
    let schema = report_schema();
    let finding = &schema["properties"]["findings"]["items"]["properties"];
    for (what, text) in [
        ("the role prompt", sandbar_agent::prompts::DEFAULT_REVIEWER_PROMPT),
        ("the finding format", finding["reproduction"]["description"].as_str().unwrap()),
    ] {
        assert!(text.contains("expose a defect in the product"), "{what} says what an experiment is for: {text}");
        assert!(text.contains("Changing a test until it goes red proves nothing about the product") || text.contains("changing a test until it goes red proves nothing about the product"), "{what} says what a red test proves: {text}");
        assert!(text.contains(said), "{what} gives the words a changed test is owned with: {text}");
        assert!(text.contains("never blocking on that basis"), "{what} says such a finding never blocks: {text}");
    }
    assert!(finding["blocking"]["description"].as_str().unwrap().contains("never true on the basis of an experiment that changed a test"), "the blocking flag says so too: {schema}");
    let role = sandbar_agent::prompts::DEFAULT_REVIEWER_PROMPT;
    assert!(role.contains("what you changed in the copy, the command you ran and what happened") && role.contains("summary of the outcome"), "the role prompt says what an experiment finding carries: {role}");
    assert!(role.contains("is a hypothesis, and says so"), "…and that a finding without it is a hypothesis: {role}");
    let reproduction = finding["reproduction"]["description"].as_str().unwrap();
    assert!(reproduction.contains("what you changed in the copy, the command you ran and what happened"), "the finding format asks for the edit, the command and the result: {reproduction}");
    assert!(reproduction.contains("say it is a hypothesis"), "…and for the word when nothing was proved: {reproduction}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_round_hands_the_reviewer_the_same_rule_in_its_prompt_and_its_tools() {
    let f = fixture("reviewer-experiment-rule", "261211-2uG5");
    let (url, bodies) = fake_gateway(json!([]), json!([]), "done", false, Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget("the fake review ends", run_round_for_test(&ctx, &f.input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    let user = rows.iter().find(|r| r.role == "user").expect("the reviewer prompt is in the transcript");
    assert!(user.text.contains("An experiment exists to expose a defect in the product"), "the round's prompt says what an experiment is for: {user:?}");
    assert!(user.text.contains("I changed the test; the red is the test's, not the product's") && user.text.contains("never blocking on that basis"), "…and what a changed test may not block on: {user:?}");
    assert!(user.text.contains("what you changed in the copy, the command you ran, and what happened"), "…and what a finding that rests on one carries: {user:?}");
    let bodies = bodies.lock().unwrap().clone();
    let tools = bodies[0]["tools"].as_array().cloned().unwrap_or_default();
    let described = |name: &str| {
        tools
            .iter()
            .find(|t| t["function"]["name"].as_str() == Some(name) || t["name"].as_str() == Some(name))
            .map(|t| t["function"]["description"].as_str().or_else(|| t["description"].as_str()).unwrap_or_default().to_owned())
            .unwrap_or_else(|| panic!("the {name} tool is offered: {tools:?}"))
    };
    let experiment = described("experiment");
    assert!(experiment.contains("expose a defect in the product") && experiment.contains("never blocking on that basis"), "the experiment tool says what it is for: {experiment}");
    let report = described("review_report");
    assert!(report.contains("the edit made in the copy, the command run and what happened") && report.contains("never blocking on that basis"), "the report tool says what a finding carries: {report}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reviewer_is_offered_the_models_own_trimming_tool_and_a_review_that_never_calls_it_is_as_before() {
    let f = fixture("reviewer-self-trim", "261214-rvEw");
    let (url, bodies) = fake_gateway(json!([]), json!([]), "done", false, Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget("the fake review ends", run_round_for_test(&ctx, &f.input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    let bodies = bodies.lock().unwrap().clone();
    let tools = bodies[0]["tools"].as_array().cloned().unwrap_or_default();
    let described = |name: &str| {
        tools
            .iter()
            .find(|t| t["function"]["name"].as_str() == Some(name) || t["name"].as_str() == Some(name))
            .map(|t| t["function"]["description"].as_str().or_else(|| t["description"].as_str()).unwrap_or_default().to_owned())
            .unwrap_or_else(|| panic!("the {name} tool is offered: {tools:?}"))
    };
    assert!(described("context_edit").contains("Call it with no ids to be listed, up to the 40 largest"), "the reviewer's context_edit is the developer's");
    assert_eq!(out.report["trims"], json!({"count": 0, "grounds": []}), "{}", out.report);
    assert!(!bodies.iter().any(|body| body["messages"].as_array().is_some_and(|messages| messages.iter().any(|m| m["tool_calls"].as_array().is_some_and(|calls| calls.iter().any(|c| c["function"]["name"] == "context_edit"))))), "the reviewer never called it");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_without_the_report_tool_is_a_failed_review_with_the_named_reason_and_a_transcript() {
    let f = fixture("reviewer-no-report", "261202-rev2");
    let (url, _) = fake_gateway(json!([]), json!([]), "done", true, Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget("the fake review ends", run_round_for_test(&ctx, &f.input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "failed");
    assert!(out.findings.is_empty());
    assert!(
        out.report["summary"].as_str().unwrap_or_default().contains("without a valid review_report"),
        "{:?}",
        out.report
    );
    assert!(out.transcript.is_file(), "the transcript keeps what the reviewer wrote");
    let row = ctx.store.session(&format!("{}-review-1", f.task)).unwrap().expect("the review index row");
    assert_eq!(row.kind, "review");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_over_its_explicit_wall_clock_is_a_failed_review_named_as_a_timeout() {
    let f = fixture("reviewer-timeout", "261202-rev3");
    let (url, _) = fake_gateway(json!([]), json!([]), "done", false, Duration::from_secs(30)).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.timeout_s = Some(1);
    let out = within_budget("the timeout stops the review", run_round_for_test(&ctx, &input, "test-token", 1)).await.unwrap();
    assert_eq!(out.status, "failed");
    assert_eq!(out.report["summary"], "review timed out after 1 s");
    assert_eq!(
        sandbar_ctl::review::review_failure_reason(&out.status, &out.report),
        "review timed out after 1 s"
    );
    assert!(out.transcript.is_file(), "the timed-out round keeps its transcript");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_absent_review_timeout_is_no_wall_clock_limit() {
    let f = fixture("reviewer-no-timeout", "261202-rev5");
    let (url, _) = fake_gateway(json!([]), json!([]), "done", false, Duration::from_secs(2)).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.timeout_s = None;
    input.stall_s = 10;
    let out = within_budget("a review with no wall-clock limit is not stopped after the old default", run_round_for_test(&ctx, &input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_review_is_a_failed_review_with_the_stall_reason() {
    let f = fixture("reviewer-stall", "261202-rev6");
    let (url, _) = fake_gateway(json!([]), json!([]), "done", false, Duration::from_secs(30)).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.timeout_s = None;
    input.stall_s = 1;
    let out = within_budget("the stall detector stops the review", run_round_for_test(&ctx, &input, "test-token", 1)).await.unwrap();
    assert_eq!(out.status, "failed");
    assert_eq!(out.report["wait_reason"], "stalled for 1 s: no model call or tool result");
    assert_eq!(sandbar_ctl::review::review_failure_reason(&out.status, &out.report), "stalled for 1 s: no model call or tool result");
    assert!(out.transcript.is_file(), "the stalled round keeps its transcript");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_passing_its_token_budget_runs_on_to_its_report_and_is_not_failed() {
    let f = fixture("reviewer-notice", "261202-rev7");
    let (url, _) = scripted_gateway(vec![
        // The first call alone is over the threshold (5k input tokens) and keeps the review
        // working: a tool call, not a plain answer.
        sse_text_usage_tool("still reading", 5_000, 5, "call-1", "read", json!({"path": "calc.py"})),
        sse_tool("report", "review_report", json!({"status": "done", "summary": "reviewed the change", "findings": [], "notes": []})) + "data: [DONE]\n\n",
    ])
    .await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.timeout_s = None;
    input.stall_s = 30;
    input.token_budget = 1_000;
    let out = within_budget("a review past its notice threshold is not stopped", run_round_for_test(&ctx, &input, "test-token", 1))
        .await
        .unwrap();
    assert_eq!(out.status, "done", "the review ran to its own report: {:?}", out.report);
    assert!(out.findings.is_empty() && out.notes.is_empty(), "its report is the review's own");
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    let notices: Vec<&str> = rows.iter().filter(|r| r.role == "system" && r.text.contains("this review used")).map(|r| r.text.as_str()).collect();
    assert_eq!(notices.len(), 1, "ONE notice line per review, not one per step: {rows:?}");
    assert!(notices[0].contains("5k tokens and 2 turns"), "the line carries the numbers: {}", notices[0]);
    assert!(out.transcript.is_file(), "the review keeps its transcript");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_marker_stops_the_review_with_the_person_reason() {
    let f = fixture("reviewer-stop", "261202-rev8");
    let run_dir = PathBuf::from(&f.input.run_dir);
    let (url, _) = fake_gateway_with_stop(json!([]), json!([]), "done", false, Duration::from_secs(30), Some(run_dir.join("stop"))).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.timeout_s = None;
    input.stall_s = 30;
    let out = within_budget("the stop marker stops the review", run_round_for_test(&ctx, &input, "test-token", 1)).await.unwrap();
    assert_eq!(out.status, "failed");
    assert_eq!(sandbar_ctl::review::review_failure_reason(&out.status, &out.report), "stopped by a person");
    assert!(!run_dir.join("stop").exists(), "the marker is consumed");
    assert!(out.transcript.is_file(), "the stopped review keeps its transcript");
    let _ = std::fs::remove_dir_all(f.d);
}

/// A stop that arrives as a round finishes can be left on disk. It belongs to that
/// round, not to the next one: the next round starts by clearing it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marker_left_by_a_finished_review_does_not_stop_the_next_one() {
    let f = fixture("reviewer-stale-stop", "261202-rev9");
    let run_dir = PathBuf::from(&f.input.run_dir);
    std::fs::write(run_dir.join("stop"), "stopped by a person").unwrap();
    let (url, _) = fake_gateway(json!([]), json!([]), "done", false, Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.timeout_s = None;
    input.stall_s = 30;
    let out = within_budget("the review ends", run_round_for_test(&ctx, &input, "test-token", 1)).await.unwrap();
    assert_eq!(out.status, "done", "a stale marker must not stop this review: {:?}", out.report);
    assert!(!run_dir.join("stop").exists(), "the stale marker is cleared at the review's start");
    let _ = std::fs::remove_dir_all(f.d);
}


#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_experiment_edits_only_the_copy_and_the_reviewed_worktree_stays_byte_identical() {
    let f = fixture("reviewer-experiment", "261208-expA");
    let status_before = git_ok(&f.wt, &["status", "--porcelain"]);
    let tree_before = git_ok(&f.wt, &["rev-parse", "HEAD^{tree}"]);
    let file_before = std::fs::read_to_string(f.wt.join("calc.py")).unwrap();
    let copy = PathBuf::from(&f.input.run_dir).join("state").join("review-1").join("experiment").join("app");
    let edited = copy.join("calc.py");
    let reproduction = "changed return a + b to return a - b in the copy; ran grep 'return a - b' there; it printed the edited line, so the copy held the change while the reviewed worktree still held a + b";
    let experiment = sse_tool("call-1", "experiment", json!({})) + "data: [DONE]\n\n";
    let edit = sse_tool("call-2", "bash", json!({"command": format!("printf 'def add(a, b)\\n    return a - b\\n' > '{}'", edited.display())})) + "data: [DONE]\n\n";
    let prove = sse_tool("call-3", "bash", json!({"command": format!("grep -n 'return a - b' '{}'", edited.display())})) + "data: [DONE]\n\n";
    let report = sse_tool("report", "review_report", json!({
        "status": "done",
        "summary": "proved the branch by editing the copy",
        "findings": [{
            "blocking": true,
            "file": "calc.py",
            "line": 2,
            "title": "the changed line is not exercised by a test",
            "detail": "The experiment copy shows the difference the change makes.",
            "spec_quote": "Change calc.py.",
            "reproduction": reproduction
        }],
        "notes": []
    })) + "data: [DONE]\n\n";
    let (url, calls) = scripted_gateway(vec![experiment, edit, prove, report]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget(
        "the experiment round ends",
        run_round_for_test_with_tools(&ctx, &f.input, "test-token", 1, host_bash(f.wt.clone(), 30.0)),
    )
    .await
    .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(calls.load(Ordering::SeqCst), 4, "the experiment, the edit, the proof, the report");
    assert_eq!(out.findings.len(), 1);
    assert_eq!(out.findings[0].reproduction, reproduction, "the experiment is carried by the finding's existing reproduction field");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.head, "the reviewed worktree's HEAD did not move");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), status_before, "the reviewed worktree's status is exactly what it was");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD^{tree}"]), tree_before, "the tree a landing would carry is the developer's tree");
    assert_eq!(std::fs::read_to_string(f.wt.join("calc.py")).unwrap(), file_before, "the edit exists only in the copy");
    assert!(!copy.exists(), "the copy is disposed when the round ends");
    assert_eq!(git_ok(&f.wt, &["worktree", "list", "--porcelain"]).matches("worktree ").count(), 2, "no worktree entry is left behind for the copy");
    let results = tool_results(&out).await;
    assert!(results.iter().any(|(name, r)| name == "experiment" && r.contains(&copy.to_string_lossy().to_string())), "the experiment tool answered the copy's path: {results:?}");
    assert!(results.iter().any(|(name, r)| name == "bash" && r.contains("return a - b")), "a command run in the copy saw the edit: {results:?}");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_experiment_reuses_one_copy_and_the_build_directory_the_first_run_wrote() {
    let f = fixture("reviewer-experiment-reuse", "261208-expB");
    let copy = PathBuf::from(&f.input.run_dir).join("state").join("review-1").join("experiment").join("app");
    let experiment = sse_tool("call-1", "experiment", json!({})) + "data: [DONE]\n\n";
    let build = sse_tool("call-2", "bash", json!({"command": format!("mkdir -p '{}/build' && printf built > '{}/build/marker'", copy.display(), copy.display())})) + "data: [DONE]\n\n";
    let again = sse_tool("call-3", "experiment", json!({})) + "data: [DONE]\n\n";
    let prove = sse_tool("call-4", "bash", json!({"command": format!("cat '{}/build/marker'", copy.display())})) + "data: [DONE]\n\n";
    let report = sse_tool("report", "review_report", json!({
        "status": "done", "summary": "ran the test twice in one copy", "findings": [], "notes": []
    })) + "data: [DONE]\n\n";
    let (url, calls) = scripted_gateway(vec![experiment, build, again, prove, report]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget(
        "the reuse round ends",
        run_round_for_test_with_tools(&ctx, &f.input, "test-token", 1, host_bash(f.wt.clone(), 30.0)),
    )
    .await
    .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(calls.load(Ordering::SeqCst), 5);
    let results = tool_results(&out).await;
    let answers: Vec<&str> = results.iter().filter(|(name, _)| name == "experiment").map(|(_, r)| r.as_str()).collect();
    assert_eq!(answers.len(), 2, "the tool was asked twice: {results:?}");
    assert_eq!(answers[0], answers[1], "the second ask answers the same copy, not a fresh one");
    assert!(answers[0].contains(&copy.to_string_lossy().to_string()), "{}", answers[0]);
    assert!(results.iter().any(|(name, r)| name == "bash" && r.trim() == "built"), "the build output the first run wrote is there for the second: {results:?}");
    assert!(!copy.exists(), "the copy is disposed when the round ends");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_experiment_works_in_a_docs_only_repository_with_no_build_step_and_no_compiled_language() {
    let f = fixture_with(
        "reviewer-experiment-docs",
        "261208-expE",
        &[("README.md", "# ledger\n\nA ledger with no build step.\n"), ("docs/spec.md", "# Spec\n\n## Rows\n\n- one\n")],
        &[("docs/spec.md", "# Spec\n\n## Rows\n\n- one\n- two\n")],
        "Add the second row to docs/spec.md.",
    );
    let copy = PathBuf::from(&f.input.run_dir).join("state").join("review-1").join("experiment").join("app");
    let doc = copy.join("docs/spec.md");
    let worktree_doc = std::fs::read_to_string(f.wt.join("docs/spec.md")).unwrap();
    let experiment = sse_tool("call-1", "experiment", json!({})) + "data: [DONE]\n\n";
    let edit = sse_tool("call-2", "bash", json!({"command": format!("printf -- '- three\\n' >> '{}'", doc.display())})) + "data: [DONE]\n\n";
    let count = sse_tool("call-3", "bash", json!({"command": format!("grep -c '^- ' '{}'", doc.display())})) + "data: [DONE]\n\n";
    let report = sse_tool("report", "review_report", json!({
        "status": "done",
        "summary": "proved the row count in the copy of a documentation-only repository",
        "findings": [],
        "notes": []
    })) + "data: [DONE]\n\n";
    let (url, calls) = scripted_gateway(vec![experiment, edit, count, report]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget(
        "the docs-only round ends",
        run_round_for_test_with_tools(&ctx, &f.input, "test-token", 1, host_bash(f.wt.clone(), 30.0)),
    )
    .await
    .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let results = tool_results(&out).await;
    assert!(results.iter().any(|(name, r)| name == "experiment" && r.contains(&copy.to_string_lossy().to_string())), "the copy is offered with no build step at all: {results:?}");
    assert!(results.iter().any(|(name, r)| name == "bash" && r.trim() == "3"), "a plain shell command counted the copy's edited document: {results:?}");
    assert_eq!(std::fs::read_to_string(f.wt.join("docs/spec.md")).unwrap(), worktree_doc, "the reviewed document is untouched");
    let status = git_ok(&f.wt, &["status", "--porcelain"]);
    assert_eq!(status, "", "the reviewed worktree has no change of its own: {status}");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.head);
    assert!(!copy.exists(), "the copy is disposed when the round ends");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_experiment_runs_a_check_the_project_declares_as_its_own_shell_command() {
    let f = fixture_with(
        "reviewer-experiment-shell-check",
        "261208-expF",
        &[("ledger.txt", "rows: 2\n"), ("check.sh", "#!/bin/sh\nset -eu\ntest \"$(cat ledger.txt)\" = \"rows: 2\"\n")],
        &[("ledger.txt", "rows: 3\n"), ("check.sh", "#!/bin/sh\nset -eu\ntest \"$(cat ledger.txt)\" = \"rows: 3\"\n")],
        "Record the third row in ledger.txt and keep check.sh green.",
    );
    let copy = PathBuf::from(&f.input.run_dir).join("state").join("review-1").join("experiment").join("app");
    let experiment = sse_tool("call-1", "experiment", json!({})) + "data: [DONE]\n\n";
    let green = sse_tool("call-2", "bash", json!({"command": format!("cd '{}' && sh ./check.sh && printf green", copy.display())})) + "data: [DONE]\n\n";
    let edit = sse_tool("call-3", "bash", json!({"command": format!("printf 'rows: 4\\n' > '{}/ledger.txt'", copy.display())})) + "data: [DONE]\n\n";
    let red = sse_tool("call-4", "bash", json!({"command": format!("cd '{}'; sh ./check.sh; printf 'exit %s' $?", copy.display())})) + "data: [DONE]\n\n";
    let reproduction = "in the experiment copy ran `sh ./check.sh` after the developer's change: green; changed ledger.txt to `rows: 4` and ran it again: exit 1, so the project's own check does guard the ledger";
    let report = sse_tool("report", "review_report", json!({
        "status": "done",
        "summary": "proved the project's own shell check is sensitive to the ledger",
        "findings": [{
            "blocking": false,
            "file": "ledger.txt",
            "line": 1,
            "title": "the check covers the ledger line",
            "detail": "The experiment shows check.sh fails when the count is wrong.",
            "spec_quote": "Record the third row in ledger.txt and keep check.sh green.",
            "reproduction": reproduction
        }],
        "notes": []
    })) + "data: [DONE]\n\n";
    let (url, calls) = scripted_gateway(vec![experiment, green, edit, red, report]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget(
        "the shell-check round ends",
        run_round_for_test_with_tools(&ctx, &f.input, "test-token", 1, host_bash(f.wt.clone(), 30.0)),
    )
    .await
    .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(calls.load(Ordering::SeqCst), 5);
    let results = tool_results(&out).await;
    assert!(results.iter().any(|(name, r)| name == "bash" && r.trim() == "green"), "the project's own check ran green in the copy: {results:?}");
    assert!(results.iter().any(|(name, r)| name == "bash" && r.trim() == "exit 1"), "the same check went red after the copy's edit: {results:?}");
    assert_eq!(out.findings.len(), 1);
    assert_eq!(out.findings[0].reproduction, reproduction, "the finding carries the experiment");
    assert_eq!(std::fs::read_to_string(f.wt.join("ledger.txt")).unwrap(), "rows: 3\n", "the reviewed ledger is the developer's");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "", "the reviewed worktree has no change of its own");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.head);
    assert!(!copy.exists(), "the copy is disposed when the round ends");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_experiment_can_start_over_and_the_copy_holds_the_developer_tree_again() {
    let f = fixture("reviewer-experiment-reset", "261208-expG");
    let copy = PathBuf::from(&f.input.run_dir).join("state").join("review-1").join("experiment").join("app");
    let edited = copy.join("calc.py");
    let experiment = sse_tool("call-1", "experiment", json!({})) + "data: [DONE]\n\n";
    let edit = sse_tool("call-2", "bash", json!({"command": format!("printf 'def add(a, b)\\n    return a - b\\n' > '{}'", edited.display())})) + "data: [DONE]\n\n";
    let before = sse_tool("call-3", "bash", json!({"command": format!("grep -n 'return a' '{}'", edited.display())})) + "data: [DONE]\n\n";
    let again = sse_tool("call-4", "experiment", json!({"reset": true})) + "data: [DONE]\n\n";
    let after = sse_tool("call-5", "bash", json!({"command": format!("grep -n 'return a' '{}'", edited.display())})) + "data: [DONE]\n\n";
    let report = sse_tool("report", "review_report", json!({
        "status": "done", "summary": "started the copy over", "findings": [], "notes": []
    })) + "data: [DONE]\n\n";
    let (url, calls) = scripted_gateway(vec![experiment, edit, before, again, after, report]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget(
        "the reset round ends",
        run_round_for_test_with_tools(&ctx, &f.input, "test-token", 1, host_bash(f.wt.clone(), 30.0)),
    )
    .await
    .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(calls.load(Ordering::SeqCst), 6);
    let results = tool_results(&out).await;
    let answers: Vec<&str> = results.iter().filter(|(name, _)| name == "experiment").map(|(_, r)| r.as_str()).collect();
    assert_eq!(answers.len(), 2, "the tool was asked twice: {results:?}");
    assert!(answers[1].starts_with("Started over"), "the second ask says the copies were made again: {}", answers[1]);
    let read_back: Vec<&str> = results.iter().filter(|(name, _)| name == "bash").map(|(_, r)| r.trim()).collect();
    assert_eq!(read_back.len(), 3, "the edit and the two reads: {results:?}");
    assert_eq!(read_back[1..], ["2:    return a - b", "2:    return a + b  # changed"], "the edit was in the copy, and the reset put the developer's line back: {results:?}");
    assert_eq!(std::fs::read_to_string(f.wt.join("calc.py")).unwrap(), "def add(a, b):\n    return a + b  # changed\n", "the reviewed worktree is still the developer's");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "", "the reviewed worktree has no change of its own");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.head);
    assert!(!copy.exists(), "the copy is disposed when the round ends");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_that_does_not_experiment_makes_no_copy() {
    let f = fixture("reviewer-no-experiment", "261208-expC");
    let experiments = PathBuf::from(&f.input.run_dir).join("state").join("review-1").join("experiment");
    let report = sse_tool("report", "review_report", json!({
        "status": "done", "summary": "read the change and found nothing", "findings": [], "notes": []
    })) + "data: [DONE]\n\n";
    let (url, calls) = scripted_gateway(vec![report]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = within_budget(
        "the review ends",
        run_round_for_test_with_tools(&ctx, &f.input, "test-token", 1, host_bash(f.wt.clone(), 30.0)),
    )
    .await
    .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!experiments.exists(), "a review that never experiments makes no copy");
    assert_eq!(git_ok(&f.wt, &["worktree", "list", "--porcelain"]).matches("worktree ").count(), 2, "the repository still has only its own worktrees");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_whose_experiment_outlives_the_stall_window_is_a_stalled_review_not_a_failing_finding() {
    let f = fixture("reviewer-experiment-stall", "261208-expD");
    let copy = PathBuf::from(&f.input.run_dir).join("state").join("review-1").join("experiment").join("app");
    let experiment = sse_tool("call-1", "experiment", json!({})) + "data: [DONE]\n\n";
    let slow = sse_tool("call-2", "bash", json!({"command": "sleep 30"})) + "data: [DONE]\n\n";
    let (url, _) = scripted_gateway(vec![experiment, slow]).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let mut input = f.input;
    input.timeout_s = None;
    input.stall_s = 2;
    let out = within_budget(
        "the stalled review ends",
        run_round_for_test_with_tools(&ctx, &input, "test-token", 1, host_bash(input_first_worktree(&input), 30.0)),
    )
    .await
    .unwrap();
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert!(out.findings.is_empty(), "a stalled experiment is not turned into a finding: {:?}", out.findings);
    assert_eq!(out.report["wait_reason"], "stalled for 2 s: no model call or tool result");
    assert_eq!(
        sandbar_ctl::review::review_failure_reason(&out.status, &out.report),
        "stalled for 2 s: no model call or tool result",
        "the report says the review stalled"
    );
    let results = tool_results(&out).await;
    assert!(results.iter().any(|(name, r)| name == "experiment" && r.contains(&copy.to_string_lossy().to_string())), "the experiment ran before the stall: {results:?}");
    assert!(!copy.exists(), "the copy is disposed when the stalled round ends");
    let _ = std::fs::remove_dir_all(f.d);
}

fn input_first_worktree(input: &ReviewIn) -> PathBuf {
    PathBuf::from(&input.worktrees[0].worktree)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_that_ends_beside_a_suite_in_the_reviewed_worktree_leaves_the_suite_and_the_tree_alone() {
    use sandbar_agent::sweep::{TURN_VAR, TurnSweep};
    use std::os::unix::process::CommandExt as _;
    let f = fixture("reviewer-beside-a-suite", "261213-b9Dz");
    let (url, bodies) = fake_gateway(json!([]), json!([]), "done", false, Duration::from_millis(2_000)).await;
    let mut ctx = f.ctx.clone();
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let input = f.input.clone();
    let review = tokio::spawn(async move { within_budget("the review ends", run_round_for_test(&ctx, &input, "test-token", 1)).await });
    wait_until("the review began and asked the model", || !bodies.lock().unwrap().is_empty()).await;
    let spinner = "i=0; while [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done";
    let suite = TurnSweep::new(&format!("builtin-host-command-{}", std::process::id()));
    let _suite_sweep = suite.guard();
    let suite_command = std::process::Command::new("/bin/bash").args(["-c", spinner]).current_dir(&f.wt).env(TURN_VAR, suite.turn()).process_group(0).spawn().unwrap();
    let suite_pid = suite_command.id();
    suite.started(suite_pid);
    let bystander = std::process::Command::new("/bin/bash").args(["-c", spinner]).current_dir(&f.wt).env_remove(TURN_VAR).process_group(0).spawn().unwrap();
    let bystander_pid = bystander.id();
    let out = review.await.unwrap().unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    let found = &out.report["processes_stopped"];
    assert_eq!(found["found"], json!(0), "the review's sweep found nothing to stop: a suite another turn runs in the reviewed tree, and a process of nobody's there, are not the review's: {found}");
    let table = sandbar_agent::sweep::processes();
    assert!(table.iter().any(|p| p.pid == suite_pid && !p.zombie), "the suite's command outlives the review");
    assert!(table.iter().any(|p| p.pid == bystander_pid && !p.zombie), "a process of nobody's in the reviewed tree outlives the review");
    for pid in [suite_pid, bystander_pid] {
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
    }
    drop(_suite_sweep);
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_same_round_infra_retry_continues_the_same_reviewer_transcript_and_history() {
    if !sandbox_exec_available() {
        eprintln!("sandbox-exec is not available: skipping");
        return;
    }
    let f = fixture("review-retry-same-round", "261228-rtry");
    let (url1, _) = fake_gateway(json!([]), json!([]), "done", true, Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url1, &url1);
    let out1 = tokio::time::timeout(Duration::from_secs(60), run_round_for_test(&ctx, &f.input, "test-token", 1))
        .await
        .expect("first attempt finishes")
        .expect("first attempt returns");
    assert_eq!(out1.status, "failed", "no review_report is a failed review");

    let (url2, bodies2) = fake_gateway(json!([]), json!([]), "done", false, Duration::ZERO).await;
    ctx.gateway = Gateway::with_proxy(&url2, &url2);
    let mut retry_input = f.input.clone();
    retry_input.retry_note = Some("review: http error 503: upstream_rate_limited".into());
    let out2 = tokio::time::timeout(Duration::from_secs(60), run_round_for_test(&ctx, &retry_input, "test-token", 1))
        .await
        .expect("retry finishes")
        .expect("retry returns");
    assert_eq!(out2.status, "done", "{:?}", out2.report);
    assert_eq!(out1.transcript, out2.transcript, "an infra retry of a review round appends to review-N.jsonl instead of starting a new round file");

    let bodies = bodies2.lock().unwrap().clone();
    let msgs = bodies[0]["messages"].as_array().cloned().unwrap_or_default();
    let all = serde_json::to_string(&msgs).unwrap_or_default();
    assert!(all.contains("Change calc.py."), "the prior attempt's prompt is still in the continued session history");
    assert!(all.contains("I could not finish the review."), "the prior attempt's assistant message is in the continued history");
    let last_user = msgs.iter().rev().find(|m| m["role"].as_str() == Some("user")).cloned().expect("a user message");
    let text = last_user["content"].as_str().unwrap_or_default();
    assert!(text.contains("transient gateway or provider error") && text.contains("http error 503"), "{text}");
    assert!(!text.contains("You are the reviewer test role"), "the retry sends a short continuation note, not a duplicate full brief");

    let rows = sandbar_agent::transcript::read_transcript(&out2.transcript).await.expect("appended review transcript parses");
    assert!(rows.iter().any(|r| r.role == "assistant"), "live/transcript reader still reads the appended session");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_re_review_continues_prior_reviewer_history_and_carries_the_multi_repo_delta_diff() {
    if !sandbox_exec_available() {
        eprintln!("sandbox-exec is not available: skipping");
        return;
    }
    let f = fixture("review-rework-delta", "261228-rrew");
    let kdir = f.d.join("ws/knowledge");
    std::fs::create_dir_all(&kdir).unwrap();
    git_ok(&kdir, &["init", "-q", "-b", "main"]);
    std::fs::write(kdir.join("notes.md"), "original note\n").unwrap();
    git_ok(&kdir, &["add", "-A"]);
    git_ok(&kdir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init knowledge"]);
    let kbase = git_ok(&kdir, &["rev-parse", "HEAD"]);
    let krepo = RepoTarget {
        id: "knowledge".into(),
        branch: "main".into(),
        mode: "fast-forward".into(),
        base_commit: kbase,
        worktree: kdir.to_string_lossy().into_owned(),
    };

    let prior_finding = json!({
        "blocking": true,
        "file": "calc.py",
        "line": 2,
        "title": "return value misses multiplication",
        "detail": "add changed semantics",
        "spec_quote": "Change calc.py.",
        "reproduction": "read calc.py"
    });
    let (url1, _) = fake_gateway(json!([prior_finding]), json!([]), "done", false, Duration::ZERO).await;
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url1, &url1);
    let mut input1 = f.input.clone();
    input1.worktrees = vec![input1.worktrees[0].clone(), krepo.clone()];
    input1.repos = input1.worktrees.clone();
    let out1 = tokio::time::timeout(Duration::from_secs(60), run_round_for_test(&ctx, &input1, "test-token", 1))
        .await
        .expect("round 1 finishes")
        .expect("round 1 returns");
    assert_eq!(out1.status, "done", "{:?}", out1.report);
    assert_eq!(out1.findings.len(), 1);

    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return (a + b) * 2  # rework fix\n").unwrap();
    git_ok(&f.wt, &["add", "-A"]);
    git_ok(&f.wt, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "rework calc"]);
    std::fs::write(kdir.join("notes.md"), "updated note after rework\n").unwrap();
    git_ok(&kdir, &["add", "-A"]);
    git_ok(&kdir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "rework notes"]);

    let (url2, bodies2) = fake_gateway(json!([]), json!([]), "done", false, Duration::ZERO).await;
    ctx.gateway = Gateway::with_proxy(&url2, &url2);
    let mut input2 = input1.clone();
    input2.round = 2;
    input2.continuation = Some(sandbar_agent::types::ReviewContinuation {
        prior_round: 1,
        prior_findings: out1.findings.clone(),
    });
    let out2 = tokio::time::timeout(Duration::from_secs(60), run_round_for_test(&ctx, &input2, "test-token", 2))
        .await
        .expect("round 2 finishes")
        .expect("round 2 returns");
    assert_eq!(out2.status, "done", "{:?}", out2.report);
    assert_ne!(out1.transcript, out2.transcript);
    assert_eq!(out2.transcript.file_name().unwrap().to_string_lossy(), "review-2.jsonl");

    let bodies = bodies2.lock().unwrap().clone();
    let msgs = bodies[0]["messages"].as_array().cloned().unwrap_or_default();
    let all = serde_json::to_string(&msgs).unwrap_or_default();
    assert!(all.contains("return value misses multiplication"), "prior review's own tool report is part of the continued session history");
    let last_user = msgs.iter().rev().find(|m| m["role"].as_str() == Some("user")).cloned().expect("re-review prompt");
    let text = last_user["content"].as_str().unwrap_or_default();
    assert!(text.contains("Delta diff since the previous review"), "{text}");
    assert!(text.contains("### app") && text.contains("### knowledge"), "delta covers both repositories: {text}");
    assert!(text.contains("+    return (a + b) * 2") && text.contains("+updated note after rework"), "delta shows changes made after round 1: {text}");
    assert!(text.contains("return value misses multiplication"), "prior blocking finding is named for verification: {text}");
    assert!(text.contains("Do not re-run expensive experiments"), "re-review instruction about experiments is present: {text}");

    let rows = sandbar_agent::transcript::read_transcript(&out2.transcript).await.expect("round 2 transcript parses");
    assert!(rows.iter().any(|r| r.role == "assistant"), "seeded and new assistant turns parse through the transcript reader");
    let raw_entries = sandbar_agent::history::transcript_entries(&out2.transcript).await.unwrap();
    assert!(raw_entries.iter().any(|e| matches!(e, Entry::Custom(c) if c.custom_type == sandbar_agent::reviewer::REVIEW_HEADS_ENTRY)), "round 2 also records its reviewed HEADs for a later delta");
    let _ = std::fs::remove_dir_all(f.d);
}
