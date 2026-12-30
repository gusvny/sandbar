//! The task-agent tests: the developer round in process (profile, fake provider, blocked
//! report, timeout), moved with the round from `control/src/task_agent.rs`.
//!
//! They are an integration test because they run against the control plane's real store and
//! gateway client; the crate under test and the control plane are two ordinary dependencies
//! here, so a round's `Ctx` is built from control's own `Store` and `Gateway`.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

use rpi_harness::session::types::Entry;

use sandbar_agent::round_token::{Renewal, RoundToken};
use sandbar_agent::services::{Ctx, IssuedToken};
use sandbar_agent::task_agent::{HANDOVER_INSTRUCTION, HANDOVER_LEAD, NOTES_LEAD, RoundOut, commit_message, normalize_report, run_failure_report, run_round, run_round_with_tools};
use sandbar_agent::types::{AgentIn, RepoTarget, RoundCause, round_cause};
use sandbar_agent::waits::{Wait, WaitKind};


use sandbar_ctl::gateway::Gateway;
use sandbar_ctl::store::Store;
use sandbar_ctl::test_dir;
use sandbar_ctl::worktrees;

fn git_ok(dir: &Path, args: &[&str]) -> String {
    sandbar_agent::git::git(dir, args).unwrap()
}

struct Fixture {
    d: PathBuf,
    ctx: Ctx<Store, Gateway>,
    input: AgentIn,
    wt: PathBuf,
    base: String,
    task: String,
}

fn fixture(tag: &str, task: &str) -> Fixture {
    fixture_with_file(tag, task, None)
}

fn fixture_with_file(tag: &str, task: &str, extra: Option<(&str, &str)>) -> Fixture {
    let d = test_dir(tag);
    let ws = d.join("ws");
    let main = ws.join("app");
    std::fs::create_dir_all(&main).unwrap();
    git_ok(&main, &["init", "-q", "-b", "main"]);
    std::fs::write(main.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
    if let Some((name, text)) = extra {
        std::fs::write(main.join(name), text).unwrap();
    }
    git_ok(&main, &["add", "-A"]);
    git_ok(&main, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]);
    let base = git_ok(&main, &["rev-parse", "HEAD"]);
    let run_dir = ws.join(".sandbar/runs").join(task).join("run");
    std::fs::create_dir_all(&run_dir).unwrap();
    let wt = sandbar_agent::types::task_worktree_dir(run_dir.parent().unwrap(), task, "app");
    worktrees::create(&main, &wt, &base).unwrap();
    let store = Store::open(&d.join("home")).unwrap();
    let ctx = Ctx { store, gateway: Gateway::new("http://127.0.0.1:1"), data_dir: d.join("home") };
    let repo = RepoTarget {
        id: "app".into(),
        branch: "main".into(),
        mode: "fast-forward".into(),
        base_commit: base.clone(),
        worktree: wt.to_string_lossy().into_owned(),
    };
    let input = AgentIn { github_auth: None,
        task: task.into(),
        project: "demo".into(),
        repo: repo.clone(),
        repos: vec![repo],
        declared_repos: vec!["app".into()],
        spec: "Change calc.py.".into(),
        run_dir: run_dir.to_string_lossy().into_owned(),
        role: "developer".into(),
        model: Some("deepseek-v4-flash".into()),
        fallback: Vec::new(),
        declared_model: String::new(),
        thinking: "medium".into(),
        role_prompt: "You are a test role.".into(),
        permission: "read-only".into(),
        verifications: Vec::new(),
        verification_tools: Default::default(),
        checks_summary: None,
        round: 1,
        rework: false,
        resume: false,
        rebase_resolution: false,
        agent_timeout: Some(30),
        agent_stall_s: sandbar_agent::types::DEFAULT_AGENT_STALL_S,
        agent_token_budget: sandbar_agent::types::DEFAULT_AGENT_TOKEN_BUDGET,
        agent_turn_budget: sandbar_agent::types::DEFAULT_AGENT_TURN_BUDGET,
        build_cache: None,
    };
    Fixture { d, ctx, input, wt, base, task: task.into() }
}

#[derive(Clone)]
struct Fake {
    calls: Arc<AtomicUsize>,
    worktree: PathBuf,
    report: Value,
    delay: Duration,
    bodies: Arc<StdMutex<Vec<Value>>>,
    /// When set, the first chat call writes the stop marker there: a stop a person made
    /// while this round was running.
    stop_at: Option<PathBuf>,
}

async fn fake_chat(State(st): State<Fake>, Json(body): Json<Value>) -> Response {
    st.bodies.lock().unwrap().push(body);
    if let Some(p) = &st.stop_at {
        std::fs::write(p, "stopped by a person").unwrap();
    }
    let n = st.calls.fetch_add(1, Ordering::SeqCst);
    if n == 0 {
        if !st.delay.is_zero() {
            tokio::time::sleep(st.delay).await;
        }
        if !st.worktree.as_os_str().is_empty() {
            std::fs::write(st.worktree.join("calc.py"), "def add(a, b):\n    return a + b  # changed\n").unwrap();
        }
        let args = json!({
            "status": st.report["status"],
            "summary": "Implemented the change",
            "files_changed": ["calc.py"],
            "verified": ["cargo test --locked: 333 passed"],
            "not_verified": ["front-end views: needs the host"],
            "tests_run": ["cargo test --locked"],
            "open_questions": [],
        });
        let tool = json!({"choices": [{"delta": {"tool_calls": [{
            "index": 0, "id": "call-1",
            "function": {"name": "final_report", "arguments": args.to_string()}
        }]}, "finish_reason": "tool_calls"}]});
        return ([(header::CONTENT_TYPE, "text/event-stream")], format!("data: {tool}\n\ndata: [DONE]\n\n")).into_response();
    }
    let text = json!({"choices": [{"delta": {"content": "done"}, "finish_reason": "stop"}]});
    ([(header::CONTENT_TYPE, "text/event-stream")], format!("data: {text}\n\ndata: [DONE]\n\n")).into_response()
}

async fn fake_gateway(worktree: &Path, status: &str, delay: Duration) -> (String, Arc<StdMutex<Vec<Value>>>) {
    fake_gateway_with_stop(worktree, status, delay, None).await
}

/// A fake gateway whose first chat call writes a stop marker, so a test can stop a round
/// after it has begun (a marker written before the round starts belongs to no round).
async fn fake_gateway_with_stop(worktree: &Path, status: &str, delay: Duration, stop_at: Option<PathBuf>) -> (String, Arc<StdMutex<Vec<Value>>>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let bodies = Arc::new(StdMutex::new(Vec::new()));
    let app = Router::new().route("/v1/chat/completions", post(fake_chat)).with_state(Fake {
        calls: Arc::new(AtomicUsize::new(0)),
        worktree: worktree.to_path_buf(),
        report: json!({"status": status}),
        delay,
        bodies: bodies.clone(),
        stop_at,
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
    (format!("http://{addr}"), bodies)
}

#[test]
fn the_task_profile_allows_writes_only_in_the_worktrees_state_and_transcript() {
    let roots = vec![PathBuf::from("/work/runs/t1/app"), PathBuf::from("/work/runs/t1/lib")];
    let state = Path::new("/work/runs/t1/run/state/agent-1");
    let transcript = PathBuf::from("/data/sessions/tasks/2026/12/t1/agent-1.jsonl");
    let p = sandbar_agent::sandbox::sandbox_profile_for("workspace-write", &roots, state, &[transcript]).unwrap();
    assert!(p.contains("(deny default)"), "{p}");
    assert!(p.contains("(subpath \"/work/runs/t1/app\")"), "{p}");
    assert!(p.contains("(subpath \"/work/runs/t1/lib\")"), "{p}");
    assert!(p.contains("(subpath \"/work/runs/t1/run/state/agent-1\")"), "{p}");
    assert!(p.contains("(literal \"/data/sessions/tasks/2026/12/t1/agent-1.jsonl\")"), "{p}");
    assert!(!p.contains("(subpath \"/work/runs/t2"), "another task's worktree is not writable: {p}");
    assert!(!p.contains("(subpath \"/Users"), "the user's home is not writable: {p}");
    assert_eq!(p, sandbar_agent::sandbox::sandbox_profile_for("workspace-write", &roots, state, &[PathBuf::from("/data/sessions/tasks/2026/12/t1/agent-1.jsonl")]).unwrap());
}

#[test]
fn the_task_profile_round_trip_writes_inside_each_worktree_and_is_denied_outside() {
    if !sandbar_agent::sandbox::sandbox_exec_available() {
        eprintln!("sandbox-exec is unavailable on this host; skipping the task worktree round-trip test");
        return;
    }
    let dir = test_dir("task-agent-sandbox-roundtrip");
    let a = dir.join("a");
    let b = dir.join("b");
    let state = dir.join("state");
    let outside = dir.join("outside");
    for p in [&a, &b, &state, &outside] {
        std::fs::create_dir_all(p).unwrap();
    }
    let transcript = dir.join("agent-1.jsonl");
    std::fs::write(&transcript, "{}\n").unwrap();
    let profile = dir.join("policy.sb");
    std::fs::write(&profile, sandbar_agent::sandbox::sandbox_profile_for("workspace-write", &[a.clone(), b.clone()], &state, &[transcript.clone()]).unwrap()).unwrap();
    for root in [&a, &b] {
        let status = std::process::Command::new(sandbar_agent::sandbox::SANDBOX_EXEC)
            .args(["-f", profile.to_str().unwrap(), "/bin/bash", "-c", "printf inside > allowed.txt"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success(), "a write under {} succeeds", root.display());
        assert_eq!(std::fs::read_to_string(root.join("allowed.txt")).unwrap(), "inside");
    }
    let denied_path = outside.join("denied.txt");
    let denied = std::process::Command::new(sandbar_agent::sandbox::SANDBOX_EXEC)
        .args(["-f", profile.to_str().unwrap(), "/bin/bash", "-c", &format!("printf outside > {}", denied_path.display())])
        .current_dir(&a)
        .status()
        .unwrap();
    assert!(!denied.success() || !denied_path.exists(), "a write outside the worktrees is denied");
    assert!(!denied_path.exists());
}

fn report_close(dir: &Path, message: &str) -> String {
    git_ok(dir, &["log", "-1", "--format=%s%n%an <%ae>", message])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fake_round_writes_a_transcript_reports_and_commits_in_the_worktree() {
    let f = fixture("task-agent-round", "261202-fake");
    let (url, _) = fake_gateway(&f.wt, "done", Duration::ZERO).await;
    let data_dir = f.ctx.data_dir.clone();
    let mut ctx = f.ctx;
    ctx.gateway = Gateway::with_proxy(&url, &url);
    let out = tokio::time::timeout(Duration::from_secs(30), run_round(&ctx, &f.input, "test-token", 1, None))
        .await
        .expect("the fake round ends")
        .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(out.report["summary"], "Implemented the change");
    assert_eq!(out.report["files_changed"], json!(["calc.py"]));
    assert!(out.commit.is_some());
    assert_eq!(out.session, sandbar_agent::transcript::task_round_transcript_path(&data_dir, &f.task, "agent", 1).to_string_lossy());
    assert!(out.transcript.is_file(), "the rpi-harness transcript exists");

    let text = std::fs::read_to_string(&out.transcript).unwrap();
    assert!(text.lines().next().unwrap().contains("\"kind\":\"header\""), "rpi-harness wrote its JSONL header: {text}");
    let rows = sandbar_agent::transcript::read_transcript(&out.transcript).await.unwrap();
    assert!(rows.iter().any(|r| r.role == "user" && r.text.contains("Ticket spec:\nChange calc.py.")), "{rows:?}");
    let assistant = rows.iter().find(|r| r.role == "assistant").expect("the assistant turn is in the transcript");
    let calls = assistant.tool_calls.as_ref().and_then(Value::as_array).expect("tool calls");
    assert!(calls.iter().any(|c| c["name"] == "final_report"), "{calls:?}");

    let row = ctx.store.session(&f.task).unwrap().expect("the task index row");
    assert_eq!((row.kind.as_str(), row.path.as_deref()), ("task", Some(out.transcript.to_string_lossy().as_ref())));
    let log = report_close(&f.wt, "HEAD");
    assert!(log.starts_with(&format!("ticket {}: Implemented the change\nsandbar-agent <agent@sandbar.invalid>", f.task)), "{log}");
    let body = git_ok(&f.wt, &["log", "-1", "--format=%B"]);
    assert!(body.contains("Implemented the change"), "the commit body carries the report's summary:\n{body}");
    assert!(body.contains("verified: cargo test --locked: 333 passed"), "the commit body carries the verified lines:\n{body}");
    assert!(body.contains("not verified: front-end views: needs the host"), "the commit body names what was not verified and why:\n{body}");
    assert_ne!(git_ok(&f.wt, &["rev-parse", "HEAD"]), f.base);
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "", "the worktree is clean after the commit");
    let _ = std::fs::remove_dir_all(f.d);
}

#[test]
fn the_control_plane_commit_body_carries_the_summary_and_both_verification_lists() {
    let report = json!({
        "summary": "Implemented the change and ran the project gate",
        "verified": ["cargo test --locked: 333 passed"],
        "not_verified": ["front-end views: needs the host", "sandbox round-trip: needs the host"],
    });
    let message = commit_message("261202-abcd", &report);
    assert_eq!(
        message,
        "ticket 261202-abcd: Implemented the change and ran the project gate\n\n\
         Implemented the change and ran the project gate\n\
         verified: cargo test --locked: 333 passed\n\
         not verified: front-end views: needs the host\n\
         not verified: sandbox round-trip: needs the host"
    );
}

#[test]
fn an_old_tests_run_report_still_puts_a_verified_line_in_the_commit_body() {
    let report = json!({"summary": "Implemented the change", "tests_run": ["cargo test --locked"]});
    let message = commit_message("261202-abcd", &report);
    assert!(message.contains("\nverified: cargo test --locked"), "{message}");
    assert!(!message.contains("not verified:"), "an old report has no unverified list to invent: {message}");
}

/// 261203: the class of a round's end is written where it is known — on the report — and
/// each class maps from what the round said.
#[test]
fn a_failed_run_carries_the_class_of_its_failure() {
    // The connection to the model broke: an interrupted SSE body, a reset connection, a
    // gateway's 5xx; and the harness's own word for a run the process did not see to the end.
    for message in ["sse error: interrupted", "sse error: interrupted sse body: connection closed", "http error: error sending request for url (http://127.0.0.1:8793/v1/chat/completions): connection reset by peer", "http error 502: Bad Gateway", "http error 503: Service Unavailable", "http error 429: {\"error\":{\"message\":\"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18\"}}"] {
        let report = run_failure_report("agent_error", message);
        assert_eq!(report["cause"], json!(RoundCause::Infrastructure), "{message}");
        assert_eq!(report["error"], format!("agent: {message}"));
    }
    assert_eq!(run_failure_report("interrupted", "Operation was interrupted before it could finish")["cause"], json!(RoundCause::Infrastructure));
    // The round's own failure: a tool panic, a request the provider refused.
    for message in ["task 123 panicked with message \"index out of bounds\"", "http error 401: token is unknown, revoked or expired", "the run used 1429 tokens over its limit reached"] {
        assert_eq!(run_failure_report("agent_error", message)["cause"], json!(RoundCause::Agent), "{message}");
    }
    // The stops the control plane makes itself, from the reason it stopped the round with:
    // the agent's and the reviewer's words, read by the one word-reader.
    assert_eq!(round_cause("agent round timed out after 3600 s"), RoundCause::Budget);
    assert_eq!(round_cause("review timed out after 1800 s"), RoundCause::Budget);
    assert_eq!(round_cause("stalled for 300 s: no model call or tool result"), RoundCause::Stall);
    assert_eq!(round_cause("activity cancelled or timed out while the agent ran (heartbeat rejected: cancelled)"), RoundCause::Infrastructure);
    assert_eq!(round_cause("activity cancelled or timed out while the reviewer ran (heartbeat rejected: cancelled)"), RoundCause::Infrastructure);
    assert_eq!(round_cause("stopped by a person"), RoundCause::Agent);
    // A budget report says its class, as the round writes it.
    assert_eq!(RoundCause::Budget.as_str(), "budget");
}

#[test]
fn normalize_report_keeps_the_summary_and_both_verification_lists() {
    let report = normalize_report(&json!({
        "status": "done",
        "summary": "done",
        "files_changed": ["calc.py"],
        "verified": ["cargo test --locked: green"],
        "not_verified": ["Dock: needs the host"],
        "open_questions": [],
    }))
    .expect("a valid report");
    assert_eq!(report["verified"], json!(["cargo test --locked: green"]));
    assert_eq!(report["not_verified"], json!(["Dock: needs the host"]));
    assert_eq!(report["tests_run"], json!(["cargo test --locked: green"]), "the old field follows the new one");
}

include!("task_agent/scripted_gateway.rs");
include!("task_agent/round.rs");
include!("task_agent/renewal.rs");
include!("task_agent/handover.rs");
include!("task_agent/resolution.rs");
include!("task_agent/resume.rs");
include!("task_agent/sweep.rs");
