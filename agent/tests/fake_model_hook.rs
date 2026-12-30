//! The fault suite's model hook, exercised in its own test process: an agent round uses the
//! local fake model only when SANDBAR_FAKE_MODEL_URL is set, and the round's session row says
//! `model: fake` instead of the role's real model.
//!
//! This lives outside the unit tests because the hook is process-wide environment state:
//! setting it in the unit-test binary would leak into unrelated provider tests that run in
//! parallel.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::json;

use sandbar_agent::services::Ctx;
use sandbar_agent::types::{AgentIn, RepoTarget};
use sandbar_ctl::gateway::Gateway;
use sandbar_ctl::store::Store;

fn git(dir: &Path, args: &[&str]) -> String {
    sandbar_ctl::project::git(dir, args).unwrap()
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Fixture {
    dir: PathBuf,
    ctx: Ctx<Store, Gateway>,
    input: AgentIn,
}

fn fixture(tag: &str, task: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!(
        "sandbar-fake-model-{tag}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let ws = dir.join("ws");
    let main = ws.join("app");
    std::fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    std::fs::write(main.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
    git(&main, &["add", "-A"]);
    git(
        &main,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@x",
            "commit",
            "-qm",
            "init",
        ],
    );
    let base = git(&main, &["rev-parse", "HEAD"]);
    let run_dir = ws.join(".sandbar/runs").join(task).join("run");
    std::fs::create_dir_all(&run_dir).unwrap();
    let wt = sandbar_agent::types::task_worktree_dir(run_dir.parent().unwrap(), task, "app");
    sandbar_ctl::worktrees::create(&main, &wt, &base).unwrap();
    let store = Store::open(&dir.join("home")).unwrap();
    let ctx = Ctx { store, gateway: Gateway::new("http://127.0.0.1:1"), data_dir: dir.join("home") };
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
        spec: "[[sandbar:agent-done]] Change calc.py.".into(),
        run_dir: run_dir.to_string_lossy().into_owned(),
        role: "developer".into(),
        model: Some("real-model".into()),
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
    Fixture { dir, ctx, input }
}

#[derive(Clone)]
struct Fake {
    calls: Arc<AtomicUsize>,
    auth: Arc<Mutex<Vec<String>>>,
    worktree: PathBuf,
    summary: String,
    file: String,
}

async fn fake_chat(State(st): State<Fake>, headers: HeaderMap) -> Response {
    st.calls.fetch_add(1, Ordering::SeqCst);
    st.auth.lock().unwrap().push(
        headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned(),
    );
    std::fs::write(st.worktree.join(&st.file), "changed by the fake model\n").unwrap();
    let args = json!({
        "status": "done",
        "summary": st.summary,
        "files_changed": [st.file],
        "tests_run": [],
        "open_questions": [],
    });
    let frame = json!({"choices": [{"delta": {"tool_calls": [{
        "index": 0, "id": "call-1",
        "function": {"name": "final_report", "arguments": args.to_string()}
    }]}, "finish_reason": "tool_calls"}]});
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        format!("data: {frame}\n\ndata: [DONE]\n\n"),
    )
        .into_response()
}

async fn chat_server(
    worktree: &Path,
    summary: &str,
    file: &str,
) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let auth = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/v1/chat/completions", post(fake_chat))
        .with_state(Fake {
            calls: calls.clone(),
            auth: auth.clone(),
            worktree: worktree.to_path_buf(),
            summary: summary.to_owned(),
            file: file.to_owned(),
        });
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), calls, auth)
}

struct EnvGuard {
    value: String,
}

impl EnvGuard {
    fn set(value: &str) -> EnvGuard {
        unsafe {
            std::env::set_var("SANDBAR_FAKE_MODEL_URL", value);
        }
        EnvGuard {
            value: value.to_owned(),
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        if std::env::var("SANDBAR_FAKE_MODEL_URL").ok().as_deref() == Some(self.value.as_str()) {
            unsafe {
                std::env::remove_var("SANDBAR_FAKE_MODEL_URL");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fake_model_hook_is_used_only_when_set_and_the_row_records_fake() {
    unsafe {
        std::env::remove_var("SANDBAR_FAKE_MODEL_URL");
    }

    // Phase 1: no hook. The round must call the gateway URL the Ctx carries.
    let f = fixture("off", "261202-hookoff");
    let (gateway_url, gateway_calls, gateway_auth) = chat_server(
        Path::new(&f.input.repo.worktree),
        "gateway answer",
        "gateway.txt",
    )
    .await;
    let (_fake_url, fake_calls, _fake_auth) =
        chat_server(Path::new(&f.input.repo.worktree), "fake answer", "fake.txt").await;
    let mut ctx = f.ctx.clone();
    ctx.gateway = Gateway::with_proxy(&gateway_url, &gateway_url);
    let out = tokio::time::timeout(
        Duration::from_secs(30),
        sandbar_agent::task_agent::run_round(&ctx, &f.input, "issued-token", 1, None),
    )
    .await
    .expect("the gateway round ends")
    .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(out.report["summary"], "gateway answer");
    assert_eq!(
        gateway_calls.load(Ordering::SeqCst),
        1,
        "the gateway answered the round"
    );
    assert_eq!(
        fake_calls.load(Ordering::SeqCst),
        0,
        "the fake URL is never read without the variable"
    );
    assert_eq!(
        gateway_auth.lock().unwrap().as_slice(),
        ["Bearer issued-token"]
    );
    let row = ctx
        .store
        .session("261202-hookoff")
        .unwrap()
        .expect("the round's index row");
    assert_eq!(
        row.model, "real-model",
        "without the hook the row keeps the real model"
    );
    let _ = std::fs::remove_dir_all(&f.dir);

    // Phase 2: the hook set. The same round now goes to the fake URL with the fake token,
    // and both the round's index row and the activity's model name say `fake`.
    let f = fixture("on", "261202-hookon");
    let (_gateway_url, _gateway_calls, _gateway_auth) = chat_server(
        Path::new(&f.input.repo.worktree),
        "gateway answer",
        "gateway.txt",
    )
    .await;
    let (fake_url, fake_calls, fake_auth) =
        chat_server(Path::new(&f.input.repo.worktree), "fake answer", "fake.txt").await;
    let _guard = EnvGuard::set(&fake_url);
    let out = tokio::time::timeout(
        Duration::from_secs(30),
        sandbar_agent::task_agent::run_round(&f.ctx, &f.input, "issued-token", 1, None),
    )
    .await
    .expect("the fake round ends")
    .unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(out.report["summary"], "fake answer");
    assert_eq!(
        fake_calls.load(Ordering::SeqCst),
        1,
        "the fake URL answered the round"
    );
    assert_eq!(
        fake_auth.lock().unwrap().as_slice(),
        ["Bearer fake"],
        "the hook uses a fake token"
    );
    assert_eq!(
        sandbar_agent::model::recorded_model("real-model", true),
        "fake",
        "a row records the marker rather than the role's model"
    );
    let row = f
        .ctx
        .store
        .session("261202-hookon")
        .unwrap()
        .expect("the round's index row");
    assert_eq!(
        row.model, "fake",
        "the round's session row records the fake model"
    );
    let _ = std::fs::remove_dir_all(&f.dir);
}
