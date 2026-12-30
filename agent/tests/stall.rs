use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use sandbar_agent::services::Ctx;
use sandbar_agent::task_agent::run_round;
use sandbar_agent::types::{AgentIn, RepoTarget};

use sandbar_ctl::gateway::Gateway;
use sandbar_ctl::store::Store;
use sandbar_ctl::test_dir;
use sandbar_ctl::worktrees;

struct Fixture {
    d: PathBuf,
    ctx: Ctx<Store, Gateway>,
    input: AgentIn,
    wt: PathBuf,
}

fn git_ok(dir: &Path, args: &[&str]) -> String {
    sandbar_agent::git::git(dir, args).unwrap()
}

fn fixture(tag: &str, task: &str) -> Fixture {
    let d = test_dir(tag);
    let ws = d.join("ws");
    let main = ws.join("app");
    std::fs::create_dir_all(&main).unwrap();
    git_ok(&main, &["init", "-q", "-b", "main"]);
    std::fs::write(main.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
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
        base_commit: base,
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
        agent_timeout: None,
        agent_stall_s: sandbar_agent::types::DEFAULT_AGENT_STALL_S,
        agent_token_budget: sandbar_agent::types::DEFAULT_AGENT_TOKEN_BUDGET,
        agent_turn_budget: sandbar_agent::types::DEFAULT_AGENT_TURN_BUDGET,
        build_cache: None,
    };
    Fixture { d, ctx, input, wt }
}

fn report_arguments() -> serde_json::Value {
    json!({
        "status": "done",
        "summary": "Implemented the change",
        "files_changed": ["calc.py"],
        "verified": [],
        "not_verified": [],
        "tests_run": [],
        "open_questions": [],
    })
}

async fn model_server(worktree: PathBuf, frames: usize, gap: Duration) -> (String, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let served = calls.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { break };
            let calls = served.clone();
            let worktree = worktree.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0u8; 8192];
                let (head_at, length) = loop {
                    let Ok(n) = socket.read(&mut buf).await else { return };
                    if n == 0 {
                        return;
                    }
                    request.extend_from_slice(&buf[..n]);
                    if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&request[..at]).to_ascii_lowercase();
                        let length = head.lines().find_map(|line| line.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        break (at + 4, length);
                    }
                };
                while request.len() < head_at + length {
                    let Ok(n) = socket.read(&mut buf).await else { return };
                    if n == 0 {
                        return;
                    }
                    request.extend_from_slice(&buf[..n]);
                }
                if !request.starts_with(b"POST") || !request[..head_at].windows(17).any(|w| w == b"/chat/completions") {
                    let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
                    return;
                }
                calls.fetch_add(1, Ordering::SeqCst);
                std::fs::write(worktree.join("calc.py"), "def add(a, b):\n    return a + b  # changed\n").unwrap();
                if socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n").await.is_err() {
                    return;
                }
                for step in 0..frames {
                    tokio::time::sleep(gap).await;
                    let frame = json!({"id": "chat-1", "choices": [{"delta": {"content": format!("working on step {step} ")}, "finish_reason": null}]});
                    let chunk = format!("data: {frame}\n\n");
                    if socket.write_all(format!("{:x}\r\n{chunk}\r\n", chunk.len()).as_bytes()).await.is_err() {
                        return;
                    }
                }
                if frames == 0 {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    return;
                }
                let tool = json!({"choices": [{"delta": {"tool_calls": [{
                    "index": 0, "id": "call-1",
                    "function": {"name": "final_report", "arguments": report_arguments().to_string()}
                }]}, "finish_reason": "tool_calls"}]});
                let chunk = format!("data: {tool}\n\ndata: [DONE]\n\n");
                let _ = socket.write_all(format!("{:x}\r\n{chunk}\r\n0\r\n\r\n", chunk.len()).as_bytes()).await;
                let _ = socket.flush().await;
            });
        }
    });
    (format!("http://{addr}"), calls)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_whose_model_call_keeps_streaming_past_the_stall_window_is_not_stopped_as_stalled() {
    let f = fixture("stall-streaming", "261212-stre");
    let (url, calls) = model_server(f.wt.clone(), 12, Duration::from_millis(300)).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input;
    input.agent_timeout = None;
    input.agent_stall_s = 1;
    let started = Instant::now();
    let out = tokio::time::timeout(Duration::from_secs(60), run_round(&ctx, &input, "test-token", 1, None))
        .await
        .expect("the round ends")
        .unwrap();
    assert_ne!(out.report["wait_reason"], "stalled for 1 s: no model call or tool result", "a call that keeps streaming is alive: {:?}", out.report);
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert!(started.elapsed() > Duration::from_secs(3), "the call streamed for longer than the stall window: {:?}", started.elapsed());
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the one call streamed to its end");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_whose_model_call_returns_nothing_for_the_stall_window_is_still_stopped_as_stalled() {
    let f = fixture("stall-silent", "261212-sile");
    let (url, _calls) = model_server(f.wt.clone(), 0, Duration::from_millis(300)).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let mut input = f.input;
    input.agent_timeout = None;
    input.agent_stall_s = 1;
    let started = Instant::now();
    let out = tokio::time::timeout(Duration::from_secs(30), run_round(&ctx, &input, "test-token", 1, None))
        .await
        .expect("the stall detector stops the round")
        .unwrap();
    assert_eq!(out.status, "failed");
    assert_eq!(out.report["wait_reason"], "stalled for 1 s: no model call or tool result");
    assert!(out.commit.is_none(), "a stalled round commits nothing");
    assert!(started.elapsed() < Duration::from_secs(20), "the round stopped at its stall deadline: {:?}", started.elapsed());
    let _ = std::fs::remove_dir_all(f.d);
}
