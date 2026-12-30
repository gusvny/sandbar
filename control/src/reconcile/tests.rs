use super::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use prost::Message as _;
use temporalio_client::callback_based::{CallbackBasedGrpcService, GrpcRequest, GrpcSuccessResponse};
use temporalio_client::tonic::Status;
use temporalio_common::protos::temporal::api::{
    common::v1::{Payload, Payloads, WorkflowExecution},
    enums::v1::{EventType, WorkflowExecutionStatus as ProtoStatus},
    history::v1::{
        History, HistoryEvent, WorkflowExecutionCanceledEventAttributes, WorkflowExecutionCompletedEventAttributes, WorkflowExecutionFailedEventAttributes,
        WorkflowExecutionTerminatedEventAttributes, history_event::Attributes,
    },
    workflow::v1::WorkflowExecutionInfo,
    workflowservice::v1::{
        DescribeWorkflowExecutionRequest, DescribeWorkflowExecutionResponse, GetWorkflowExecutionHistoryRequest, GetWorkflowExecutionHistoryResponse,
        StartWorkflowExecutionRequest, StartWorkflowExecutionResponse,
    },
};

use crate::events::EventLog;
use crate::store::Store;

const SPEC: &str = "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\napprove = \"landing\"\n[roles.developer]\nmodel = \"test/model\"\n";

struct Fixture {
    d: PathBuf,
    ws: PathBuf,
    repo: PathBuf,
    base: String,
    store: Store,
    ctx: Ctx,
}

fn fixture(tag: &str) -> Fixture {
    let d = crate::test_dir(tag);
    let ws = d.join("ws");
    let repo = ws.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    let g = |a: &[&str]| crate::project::git(&repo, a).unwrap();
    g(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("sandbar.project"), SPEC).unwrap();
    std::fs::write(repo.join("f"), "one\n").unwrap();
    g(&["add", "-A"]);
    g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
    let base = g(&["rev-parse", "HEAD"]);
    std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
    let store = Store::open(&d.join("home")).unwrap();
    store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
    let ctx = Ctx { store: store.clone(), events: EventLog::new(), gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"), gateway_proxy: String::new(), data_dir: d.join("home") };
    Fixture { d, ws, repo, base, store, ctx }
}

fn worktree_of(f: &Fixture, id: &str) -> PathBuf {
    crate::types::task_worktree_dir(&f.ws.join(".sandbar/runs").join(id), id, "app")
}

fn a_commit_in(f: &Fixture, id: &str, text: &str) -> String {
    let wt = worktree_of(f, id);
    std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
    crate::worktrees::create(&f.repo, &wt, &f.base).unwrap();
    let g = |a: &[&str]| crate::project::git(&wt, a).unwrap();
    std::fs::write(wt.join("work.txt"), text).unwrap();
    g(&["add", "-A"]);
    g(&["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", &format!("ticket {id}: the work")]);
    g(&["rev-parse", "HEAD"])
}

const BORN: &str = "2026-12-14T00:00:00Z";

fn task_row(f: &Fixture, id: &str, commit: Option<&str>) -> TaskRow {
    TaskRow {
        id: id.to_owned(),
        project: "demo".to_owned(),
        created_by: "host".to_owned(),
        owner: None,
        created_at: BORN.to_owned(),
        tags: json!([]),
        title: "A colour and a mark per bot".to_owned(),
        desc: "Give each bot its own colour and shape.".to_owned(),
        spec_files: json!([]),
        model_overrides: json!({}),
        workflow: "quickdev".to_owned(),
        workflow_id: Some(format!("task-{id}")),
        worktrees: json!([{ "repo": "app", "branch": "main", "base_commit": f.base, "commit": commit }]),
        rounds: 1,
        close_state: None,
        modified_at: crate::store::now(),
        interrupts: 0,
        bases: json!({}),
    }
}

async fn a_task(f: &Fixture, id: &str, commit: Option<&str>) -> TaskRow {
    let t = task_row(f, id, commit);
    insert_task(f, &t).await;
    t
}

async fn insert_task(f: &Fixture, t: &TaskRow) {
    let run_dir = f.ws.join(".sandbar/runs").join(&t.id).join("run");
    std::fs::create_dir_all(&run_dir).unwrap();
    f.store.blocking().insert_task(t).await.unwrap();
}

async fn a_done_round(f: &Fixture, id: &str, commit: &str) {
    let act = f.store.blocking().start_activity(id, "agent", Some(1)).await.unwrap();
    f.store.blocking().finish_activity(act, 600.0, "done", None, Some(12)).await.unwrap();
    f.store
        .blocking()
        .set_activity_result(act, &json!({"status": "done", "commit": commit, "report": {"summary": "Each bot now has its own colour and mark", "files_changed": ["ui/core/src/botlook.rs"], "open_questions": []}, "session": "", "token_id": "tok-1", "activity_id": act, "round": 1, "rework": false}))
        .await
        .unwrap();
}

async fn an_approval(f: &Fixture, id: &str, status: &str, actor: &str) {
    let act = f.store.blocking().start_activity(id, "approval", Some(1)).await.unwrap();
    f.store.blocking().set_activity_result(act, &json!({"decision": "approve", "reason": null, "actor": actor})).await.unwrap();
    f.store.blocking().finish_activity(act, 0.0, status, None, None).await.unwrap();
}

async fn rows_of(f: &Fixture, id: &str, kind: &str) -> Vec<ActivityRow> {
    f.store.blocking().activities_of(id).await.unwrap().into_iter().filter(|a| a.kind == kind).collect()
}

async fn task_of(f: &Fixture, id: &str) -> TaskRow {
    f.store.blocking().task(id).await.unwrap().unwrap()
}

type Run = (String, ProtoStatus, Option<RunResult>);

#[derive(Default)]
struct Fake {
    runs: Mutex<BTreeMap<String, Vec<Run>>>,
    fault: Mutex<BTreeMap<String, Status>>,
    asks: Mutex<Vec<(String, String)>>,
    histories: Mutex<Vec<String>>,
    starts: Mutex<Vec<(String, Option<TaskInput>)>>,
}

fn json_payload(v: &Value) -> Payload {
    Payload { metadata: std::collections::HashMap::from([("encoding".to_owned(), b"json/plain".to_vec())]), data: serde_json::to_vec(v).unwrap(), ..Default::default() }
}

fn close_event(status: ProtoStatus, result: RunResult) -> HistoryEvent {
    let (event_type, attributes) = match status {
        ProtoStatus::Completed => (EventType::WorkflowExecutionCompleted, Attributes::WorkflowExecutionCompletedEventAttributes(WorkflowExecutionCompletedEventAttributes {
            result: Some(Payloads { payloads: vec![json_payload(&serde_json::to_value(result).unwrap())] }),
            ..Default::default()
        })),
        ProtoStatus::Canceled => (EventType::WorkflowExecutionCanceled, Attributes::WorkflowExecutionCanceledEventAttributes(WorkflowExecutionCanceledEventAttributes::default())),
        ProtoStatus::Terminated => (EventType::WorkflowExecutionTerminated, Attributes::WorkflowExecutionTerminatedEventAttributes(WorkflowExecutionTerminatedEventAttributes::default())),
        _ => (EventType::WorkflowExecutionFailed, Attributes::WorkflowExecutionFailedEventAttributes(WorkflowExecutionFailedEventAttributes::default())),
    };
    HistoryEvent { event_id: 4, event_type: event_type as i32, attributes: Some(attributes), ..Default::default() }
}

impl Fake {
    fn with(workflow_id: &str, runs: Vec<Run>) -> Arc<Fake> {
        let fake = Arc::new(Fake::default());
        fake.runs.lock().unwrap().insert(workflow_id.to_owned(), runs);
        fake
    }

    fn failing(workflow_id: &str, status: Status) -> Arc<Fake> {
        let fake = Arc::new(Fake::default());
        fake.fault.lock().unwrap().insert(workflow_id.to_owned(), status);
        fake
    }

    fn run_of(&self, workflow_id: &str, run_id: &str) -> Option<Run> {
        let runs = self.runs.lock().unwrap();
        let mine = runs.get(workflow_id)?;
        if run_id.is_empty() {
            return mine.last().cloned();
        }
        mine.iter().find(|(id, _, _)| id == run_id).cloned()
    }

    async fn answer(self: Arc<Self>, req: GrpcRequest) -> Result<GrpcSuccessResponse, Status> {
        match req.rpc.as_str() {
            "GetSystemInfo" => Err(Status::unimplemented("Method temporal.api.workflowservice.v1.WorkflowService/GetSystemInfo is unimplemented")),
            "DescribeWorkflowExecution" => {
                let r = DescribeWorkflowExecutionRequest::decode(req.proto).map_err(|e| Status::internal(e.to_string()))?;
                let e = r.execution.unwrap_or_default();
                self.asks.lock().unwrap().push((e.workflow_id.clone(), e.run_id.clone()));
                if let Some(status) = self.fault.lock().unwrap().get(&e.workflow_id) {
                    return Err(status.clone());
                }
                let Some((run_id, status, _)) = self.run_of(&e.workflow_id, &e.run_id) else {
                    return Err(Status::not_found(format!("workflow execution not found: {}", e.workflow_id)));
                };
                let info = WorkflowExecutionInfo { execution: Some(WorkflowExecution { workflow_id: e.workflow_id, run_id }), status: status as i32, ..Default::default() };
                Ok(GrpcSuccessResponse { headers: reqwest::header::HeaderMap::new(), proto: DescribeWorkflowExecutionResponse { workflow_execution_info: Some(info), ..Default::default() }.encode_to_vec() })
            }
            "GetWorkflowExecutionHistory" => {
                let r = GetWorkflowExecutionHistoryRequest::decode(req.proto).map_err(|e| Status::internal(e.to_string()))?;
                let e = r.execution.unwrap_or_default();
                let (run_id, status, result) = self.run_of(&e.workflow_id, &e.run_id).ok_or_else(|| Status::not_found("workflow execution not found"))?;
                self.histories.lock().unwrap().push(run_id);
                let result = result.unwrap_or(RunResult { close_state: "canceled".to_owned(), reason: None, landed: Vec::new(), history_error: None });
                let history = History { events: vec![close_event(status, result)] };
                Ok(GrpcSuccessResponse { headers: reqwest::header::HeaderMap::new(), proto: GetWorkflowExecutionHistoryResponse { history: Some(history), ..Default::default() }.encode_to_vec() })
            }
            "StartWorkflowExecution" => {
                let r = StartWorkflowExecutionRequest::decode(req.proto).map_err(|e| Status::internal(e.to_string()))?;
                let input = r.input.and_then(|p| p.payloads.into_iter().next()).and_then(|p| serde_json::from_slice::<Value>(&p.data).ok()).and_then(|v| serde_json::from_value::<TaskInput>(v).ok());
                let mut starts = self.starts.lock().unwrap();
                starts.push((r.workflow_id.clone(), input));
                Ok(GrpcSuccessResponse { headers: reqwest::header::HeaderMap::new(), proto: StartWorkflowExecutionResponse { run_id: format!("run-{}", starts.len()), ..Default::default() }.encode_to_vec() })
            }
            other => Err(Status::unimplemented(format!("a test does not answer {other}"))),
        }
    }
}

async fn client_of(fake: Arc<Fake>) -> Client {
    let service = CallbackBasedGrpcService {
        callback: Arc::new(move |req: GrpcRequest| {
            let fake = fake.clone();
            Box::pin(async move { fake.answer(req).await })
        }),
    };
    let connection = temporalio_client::Connection::connect(
        temporalio_client::ConnectionOptions::new(url::Url::parse("http://127.0.0.1:1").unwrap()).service_override(service).dns_load_balancing(None).build(),
    )
    .await
    .unwrap();
    temporalio_client::Client::new(connection, temporalio_client::ClientOptions::new("default").build()).unwrap()
}

#[tokio::test]
async fn a_task_with_a_commit_that_waits_to_land_is_not_canceled_when_its_workflow_is_gone_it_waits_again_with_the_reason_written() {
    let f = fixture("reconcile-gone-with-work");
    let id = "261214-dRCm";
    let commit = a_commit_in(&f, id, "the work\n");
    a_task(&f, id, Some(&commit)).await;
    a_done_round(&f, id, &commit).await;
    an_approval(&f, id, "approved", "Otter").await;
    let fake = Arc::new(Fake::default());
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 0, "nothing was closed");
    let t = task_of(&f, id).await;
    assert!(t.close_state.is_none(), "the task stays open: {:?}", t.close_state);
    let wt = worktree_of(&f, id);
    assert!(wt.join(".git").exists(), "the worktree is intact");
    assert_eq!(crate::project::git(&wt, &["rev-parse", "HEAD"]).unwrap(), commit, "the worktree's commit is intact");
    assert_eq!(std::fs::read_to_string(wt.join("work.txt")).unwrap(), "the work\n");
    assert!(!crate::activities::rebase::branch_exists(&f.repo, &format!("sandbar/{id}")).unwrap(), "no close ran: nothing was moved onto a kept branch");
    let started = fake.starts.lock().unwrap().clone();
    assert_eq!(started.len(), 1, "one run takes the task back");
    let (workflow_id, input) = &started[0];
    assert_eq!(workflow_id, &format!("task-{id}"), "the new run lives under the task's own workflow id");
    let input = input.as_ref().expect("the run is started with the task's input");
    let again = input.reattach.as_ref().expect("the input says this run takes a lost task back");
    assert!(again.approved, "the approval the task already has stands");
    assert_eq!(again.report.status, "done", "the run starts from the recorded report of the whole round, not from a new developer round");
    assert_eq!(again.report.commit.as_deref(), Some(commit.as_str()));
    assert_eq!(input.task, id);
    assert_eq!(input.workspace, f.ws.to_string_lossy());
    assert_eq!(input.repos[0].worktree, wt.to_string_lossy());
    assert_eq!(input.approve.as_deref(), Some("landing"));
    let again_rows = rows_of(&f, id, REATTACHED).await;
    assert_eq!(again_rows.len(), 1, "one row says what happened");
    let line = again_rows[0].reason.clone().unwrap_or_default();
    assert_eq!(again_rows[0].result.as_ref().unwrap()["run_id"], "run-1");
    assert_eq!(again_rows[0].result.as_ref().unwrap()["approved"], true);
    assert!(line.contains(&format!("The task's workflow task-{id} is gone while the task was open")), "{line}");
    assert!(line.contains(&format!("with its work whole on app at {} (the worktree's HEAD)", &commit[..12])), "{line}");
    assert!(line.contains("Nothing was canceled and the worktree is kept"), "{line}");
    assert!(line.contains("takes the task back to its landing as approved"), "{line}");
    let notes = f.store.blocking().notes_of(id).await.unwrap();
    assert_eq!(notes.iter().map(|n| (n.actor.as_str(), n.text.as_str())).collect::<Vec<_>>(), vec![(BY, line.as_str())], "the line is on the task as a note");
    let events = f.ctx.events.after(0);
    assert_eq!(events.len(), 1);
    assert_eq!((events[0].kind.as_str(), events[0].change["state"].as_str(), events[0].change["run_id"].as_str()), ("task", Some(REATTACHED_EVENT), Some("run-1")));
    assert_eq!(events[0].change["reason"].as_str(), Some(line.as_str()), "the event carries the same line");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_task_no_person_approved_yet_is_taken_back_to_a_wait_not_to_a_landing() {
    let f = fixture("reconcile-gone-unapproved");
    let id = "261214-wAiT";
    let commit = a_commit_in(&f, id, "unapproved work\n");
    a_task(&f, id, Some(&commit)).await;
    a_done_round(&f, id, &commit).await;
    f.store.blocking().start_activity(id, "approval", Some(1)).await.unwrap();
    let fake = Arc::new(Fake::default());
    let client = client_of(fake.clone()).await;
    reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    let started = fake.starts.lock().unwrap().clone();
    let again = started[0].1.as_ref().and_then(|i| i.reattach.clone()).expect("a run takes the task back");
    assert!(!again.approved, "an open wait is no approval");
    assert!(again.line.contains("takes the task back through the measuring to its landing wait"), "{}", again.line);
    assert!(task_of(&f, id).await.close_state.is_none(), "still open");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_resumed_task_is_asked_about_by_its_current_run() {
    let f = fixture("reconcile-current-run");
    let id = "261214-rEsU";
    let commit = a_commit_in(&f, id, "resumed work\n");
    a_task(&f, id, Some(&commit)).await;
    a_done_round(&f, id, &commit).await;
    an_approval(&f, id, "approved", "host").await;
    let first: Run = ("run-1".to_owned(), ProtoStatus::Completed, None);
    let current: Run = ("run-2".to_owned(), ProtoStatus::Running, None);
    let fake = Fake::with(&format!("task-{id}"), vec![first, current]);
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 0);
    assert_eq!(*fake.asks.lock().unwrap(), vec![(format!("task-{id}"), String::new())], "the task is asked about by its workflow id alone, so Temporal answers for the id's current run");
    assert!(fake.starts.lock().unwrap().is_empty(), "a task whose run is alive is left alone: nothing is started again");
    assert!(rows_of(&f, id, REATTACHED).await.is_empty());
    assert!(task_of(&f, id).await.close_state.is_none());
    assert_eq!(*fake.histories.lock().unwrap(), Vec::<String>::new(), "a running run is never asked for a result: that call would wait for its end");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_task_with_no_work_is_canceled_as_today() {
    let f = fixture("reconcile-gone-no-work");
    let id = "261214-nOnE";
    let wt = worktree_of(&f, id);
    std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
    crate::worktrees::create(&f.repo, &wt, &f.base).unwrap();
    a_task(&f, id, None).await;
    let fake = Arc::new(Fake::default());
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 1);
    let t = task_of(&f, id).await;
    assert_eq!(t.close_state.as_deref(), Some("canceled"));
    let closes = rows_of(&f, id, "close").await;
    assert_eq!(closes.len(), 1);
    assert_eq!(
        closes[0].result.as_ref().and_then(|r| r.get("reason")).and_then(Value::as_str),
        Some(format!("workflow task-{id} ended without closing the task (Temporal status: gone); workflow ended without landing").as_str()),
        "the reason is today's"
    );
    assert!(!wt.exists(), "a task with no work loses its worktree as before");
    assert!(fake.starts.lock().unwrap().is_empty(), "nothing is started for a task with nothing to land");
    assert!(f.store.blocking().notes_of(id).await.unwrap().is_empty(), "and no line is written");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_task_whose_workflow_was_started_a_moment_ago_is_not_judged_on_a_run_that_may_not_be_visible_yet() {
    let f = fixture("reconcile-young");
    let id = "261214-oFkC";
    let commit = a_commit_in(&f, id, "fresh work\n");
    let mut t = task_row(&f, id, Some(&commit));
    t.created_at = crate::store::now();
    insert_task(&f, &t).await;
    let fake = Arc::new(Fake::default());
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 0, "a task younger than {YOUNG_TASK_S} s is neither closed nor started again when Temporal reports no run: 261214-oFkC was closed in the second its run began");
    assert!(fake.starts.lock().unwrap().is_empty(), "nothing is started again either");
    assert!(task_of(&f, id).await.close_state.is_none());
    assert!(rows_of(&f, id, REATTACHED).await.is_empty());
    let born = chrono::DateTime::parse_from_rfc3339(BORN).unwrap().with_timezone(&chrono::Utc);
    let then = born + chrono::Duration::seconds(YOUNG_TASK_S);
    let mut old = task_row(&f, "old", None);
    old.created_at = crate::store::now();
    assert!(young(&old, chrono::Utc::now()));
    old.created_at = BORN.to_owned();
    assert!(!young(&old, then), "a task {YOUNG_TASK_S} s old is judged");
    old.created_at = "not a date".to_owned();
    assert!(!young(&old, then), "a created_at that cannot be read does not hold a task forever");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_workflow_that_cannot_be_asked_about_is_not_read_as_gone() {
    let f = fixture("reconcile-timeout");
    let id = "261214-sLoW";
    let commit = a_commit_in(&f, id, "work under a slow server\n");
    a_task(&f, id, Some(&commit)).await;
    a_done_round(&f, id, &commit).await;
    let fake = Fake::failing(&format!("task-{id}"), Status::cancelled("Timeout expired"));
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 0, "a describe that timed out says nothing about the workflow: the task is left as it is");
    assert!(task_of(&f, id).await.close_state.is_none());
    assert!(fake.starts.lock().unwrap().is_empty(), "and nothing is started beside a run that may well be alive");
    assert!(worktree_of(&f, id).join(".git").exists());
    let paused = Fake::with(&format!("task-{id}"), vec![("run-1".to_owned(), ProtoStatus::Paused, None)]);
    let client = client_of(paused.clone()).await;
    reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert!(task_of(&f, id).await.close_state.is_none(), "a paused run is not an ended one");
    assert!(paused.starts.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_run_that_ended_with_its_own_decision_closes_the_task_with_it_even_when_the_task_has_work() {
    let f = fixture("reconcile-own-decision");
    let id = "261214-rEjC";
    let commit = a_commit_in(&f, id, "work a person rejected\n");
    a_task(&f, id, Some(&commit)).await;
    a_done_round(&f, id, &commit).await;
    let decision = RunResult { close_state: "canceled".to_owned(), reason: Some("cancelled while waiting for approval: Workflow wait cancelled".to_owned()), landed: Vec::new(), history_error: None };
    let fake = Fake::with(&format!("task-{id}"), vec![("run-1".to_owned(), ProtoStatus::Completed, Some(decision))]);
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 1);
    let t = task_of(&f, id).await;
    assert_eq!(t.close_state.as_deref(), Some("canceled"));
    let closes = rows_of(&f, id, "close").await;
    assert_eq!(closes[0].result.as_ref().and_then(|r| r.get("reason")).and_then(Value::as_str), Some("cancelled while waiting for approval: Workflow wait cancelled"), "the workflow's own reason, as before");
    assert!(fake.starts.lock().unwrap().is_empty(), "a decision the run made is not undone");
    assert_eq!(*fake.histories.lock().unwrap(), vec!["run-1".to_owned()], "an ended run is read for the result it recorded");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_terminated_run_is_a_person_s_act_and_cancels_the_task() {
    let f = fixture("reconcile-terminated");
    let id = "261214-tErM";
    let commit = a_commit_in(&f, id, "work a person terminated\n");
    a_task(&f, id, Some(&commit)).await;
    a_done_round(&f, id, &commit).await;
    let fake = Fake::with(&format!("task-{id}"), vec![("run-1".to_owned(), ProtoStatus::Terminated, None)]);
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 1);
    assert_eq!(task_of(&f, id).await.close_state.as_deref(), Some("canceled"));
    assert!(fake.starts.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn after_three_lost_workflows_the_task_is_canceled_with_its_work_kept_on_its_branch() {
    let f = fixture("reconcile-gave-up");
    let id = "261214-tHrE";
    let commit = a_commit_in(&f, id, "work the engine lost three times\n");
    a_task(&f, id, Some(&commit)).await;
    a_done_round(&f, id, &commit).await;
    for _ in 0..REATTACH_LIMIT {
        let act = f.store.blocking().start_activity(id, REATTACHED, None).await.unwrap();
        f.store.blocking().finish_activity(act, 0.0, "started", None, None).await.unwrap();
    }
    let fake = Arc::new(Fake::default());
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 1);
    assert_eq!(task_of(&f, id).await.close_state.as_deref(), Some("canceled"));
    let closes = rows_of(&f, id, "close").await;
    let reason = closes[0].result.as_ref().and_then(|r| r.get("reason")).and_then(Value::as_str).unwrap_or_default().to_owned();
    assert!(reason.contains("started the workflow again 3 times and lost it each time, so the landing has given up and the work is kept on the task's branch"), "{reason}");
    assert_eq!(crate::activities::rebase::branch_tip(&f.repo, &format!("sandbar/{id}")).unwrap(), commit, "the work is kept on the task's branch");
    assert!(fake.starts.lock().unwrap().is_empty(), "a fourth run is not started");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_worktree_that_was_removed_is_given_back_at_the_kept_commit_before_the_run_starts() {
    let f = fixture("reconcile-kept");
    let id = "261214-kEpT";
    let commit = a_commit_in(&f, id, "kept work\n");
    a_task(&f, id, Some(&commit)).await;
    a_done_round(&f, id, &commit).await;
    let wt = worktree_of(&f, id);
    crate::worktrees::remove(&f.repo, &wt).unwrap();
    assert!(!wt.exists());
    let fake = Arc::new(Fake::default());
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 0);
    assert!(wt.join(".git").exists(), "the worktree is back");
    assert_eq!(crate::project::git(&wt, &["rev-parse", "HEAD"]).unwrap(), commit, "at the commit the control plane recorded");
    assert_eq!(task_of(&f, id).await.close_state, None);
    let started = fake.starts.lock().unwrap().clone();
    assert_eq!(started.len(), 1);
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_merge_ticket_is_closed_as_before_and_never_started_again() {
    let f = fixture("reconcile-merge");
    let id = "261213-VprV";
    let commit = a_commit_in(&f, id, "a merge ticket's candidate\n");
    let mut t = task_row(&f, id, Some(&commit));
    t.workflow = crate::types::MERGE_WORKFLOW_NAME.to_owned();
    insert_task(&f, &t).await;
    let fake = Arc::new(Fake::default());
    let client = client_of(fake.clone()).await;
    let closed = reconcile(&f.ctx, &Asks { client: &client }).await.unwrap();
    assert_eq!(closed, 1, "a merge ticket whose workflow is gone closes as before");
    assert_eq!(task_of(&f, id).await.close_state.as_deref(), Some("canceled"));
    assert!(fake.starts.lock().unwrap().is_empty(), "a merge ticket is a person's to open again");
    assert_eq!(crate::activities::rebase::branch_tip(&f.repo, &format!("sandbar/{id}")).unwrap(), commit, "its work is kept on the task's branch");
    let _ = std::fs::remove_dir_all(&f.d);
}

fn task_with(workflow: &str) -> TaskRow {
    TaskRow {
        id: "t".to_owned(),
        project: "demo".to_owned(),
        created_by: "host".to_owned(),
        owner: None,
        created_at: String::new(),
        tags: json!([]),
        title: String::new(),
        desc: String::new(),
        spec_files: json!([]),
        model_overrides: json!({}),
        workflow: workflow.to_owned(),
        workflow_id: Some("task-t".to_owned()),
        worktrees: json!([]),
        rounds: 0,
        close_state: None,
        modified_at: String::new(),
        interrupts: 0,
        bases: json!({}),
    }
}

#[test]
fn only_a_lost_or_unfinished_run_looks_for_the_task_s_work() {
    let gone = Ask::Gone;
    let failed = Ask::Ended { status: "Failed".to_owned(), result: None };
    let timed_out = Ask::Ended { status: "TimedOut".to_owned(), result: None };
    for ask in [&gone, &failed, &timed_out] {
        assert_eq!(plan("quickdev", ask, false), Plan::FindWork, "{ask:?}");
        assert_eq!(plan("quickdev", ask, true), Plan::Leave, "a young task is given time before its run is judged lost: {ask:?}");
        assert_eq!(plan(crate::types::MERGE_WORKFLOW_NAME, ask, false), Plan::Close, "a merge ticket is not started again: {ask:?}");
    }
    for ask in [
        Ask::Running,
        Ask::NotEnded("Paused".to_owned()),
        Ask::NotEnded("ContinuedAsNew".to_owned()),
        Ask::NotEnded("Unknown".to_owned()),
        Ask::Unknown("Server error: status: Unavailable".to_owned()),
    ] {
        assert_eq!(plan("quickdev", &ask, false), Plan::Leave, "{ask:?}");
    }
    let own = RunResult { close_state: "canceled".to_owned(), reason: Some("rejected".to_owned()), landed: Vec::new(), history_error: None };
    assert_eq!(plan("quickdev", &Ask::Ended { status: "Completed".to_owned(), result: Some(own) }, false), Plan::Close, "a run's own decision is honored");
    assert_eq!(plan("quickdev", &Ask::Ended { status: "Completed".to_owned(), result: None }, true), Plan::Leave, "even a young one: the next pass sees it");
    assert_eq!(plan("quickdev", &Ask::Ended { status: "Canceled".to_owned(), result: None }, false), Plan::Close, "a cancel is a person's act");
    assert_eq!(plan("quickdev", &Ask::Ended { status: "Terminated".to_owned(), result: None }, false), Plan::Close, "a terminate is a person's act");
    assert_eq!(
        ended_without_closing("task-1", &Ask::Gone),
        "workflow task-1 ended without closing the task (Temporal status: gone); workflow ended without landing",
        "the reason a task with no work closes with is today's, word for word"
    );
}

#[test]
fn work_is_the_worktree_s_head_then_what_the_control_plane_recorded_then_what_was_kept() {
    let f = &fixture("reconcile-work-of");
    let commit = a_commit_in(f, "wOrK1", "one\n");
    let mut t = task_with("quickdev");
    t.id = "wOrK1".to_owned();
    t.worktrees = json!([{ "repo": "app", "branch": "main", "base_commit": f.base, "commit": null }]);
    let found = work_of(&t, Path::new(&f.ws));
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].commit.as_str(), found[0].at), (commit.as_str(), At::Head), "the worktree's HEAD is looked at first");

    let kept = a_commit_in(f, "wOrK2", "two\n");
    let mut t = task_with("quickdev");
    t.id = "wOrK2".to_owned();
    t.worktrees = json!([{ "repo": "app", "branch": "main", "base_commit": f.base, "commit": null, "kept": true, "kept_branch": "sandbar/wOrK2", "kept_commit": kept }]);
    crate::worktrees::remove(&f.repo, &worktree_of(f, "wOrK2")).unwrap();
    let found = work_of(&t, Path::new(&f.ws));
    assert_eq!((found.len(), found[0].commit.as_str(), found[0].at), (1, kept.as_str(), At::Kept), "with the worktree gone, the kept branch's commit is the work");

    let mut t = task_with("quickdev");
    t.id = "wOrK3".to_owned();
    t.worktrees = json!([{ "repo": "app", "branch": "main", "base_commit": f.base, "commit": null, "kept_commit": "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef" }]);
    assert!(work_of(&t, Path::new(&f.ws)).is_empty(), "a recorded commit the repository does not hold is no work");

    let mut t = task_with("quickdev");
    t.id = "wOrK1".to_owned();
    t.worktrees = json!([{ "repo": "app", "branch": "main", "base_commit": commit, "commit": commit }]);
    assert!(work_of(&t, Path::new(&f.ws)).is_empty(), "a worktree at its base holds no work");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[test]
fn a_run_that_takes_a_lost_task_back_runs_no_developer_round_and_honors_what_the_task_already_has() {
    let source = include_str!("../workflow/quickdev.rs");
    let lines: Vec<&str> = source.lines().map(str::trim).collect();
    let round = lines.iter().position(|l| l.starts_with("None => ctx.execute_activity(Acts::run_agent, AgentIn {")).expect("the developer round is scheduled only for a run that is not taking a task back");
    assert_eq!(lines[round - 1], "Some(again) => Ok(again.report),", "a run that takes the task back starts from the report the lost run recorded: {}", lines[round - 1]);
    assert_eq!(lines.iter().filter(|l| **l == "Some(again) => Ok(again.report),").count(), 1, "and from nothing else");
    let slot = lines.iter().position(|l| *l == "Self::await_round_slot(ctx, &task, 1, false, round_slots).await?;").expect("the first round's slot");
    assert_eq!(lines[slot - 1], "if reattached.is_none() {", "no round slot is asked for a run that runs no round: {}", lines[slot - 1]);
    assert_eq!(
        lines.iter().filter(|l| l.starts_with("let mut approval_done = input.approve.as_deref() != Some(\"landing\")")).copied().collect::<Vec<_>>(),
        vec!["let mut approval_done = input.approve.as_deref() != Some(\"landing\") || input.reattach.as_ref().is_some_and(|again| again.approved);"],
        "an approval the task already has stands in the run that takes it back"
    );
    let wait = lines.iter().position(|l| l.starts_with("let required = ctx.execute_activity(Acts::approval_required, ApprovalRequiredIn { task: task.clone(), repos: input.repos.clone(), verifications, reason: input.reattach")).expect("the wait a run that takes the task back opens carries what happened");
    assert!(lines[wait].contains("reason: input.reattach.as_ref().filter(|_| tracker.rounds <= 1).map(|again| again.line.clone())"), "its first wait says what happened; a later one, after a rework, speaks of the rework: {}", lines[wait]);
    assert_eq!(source.matches("input.reattach").count(), 3, "the workflow reads the hand-over in the three places above and nowhere else: {}", source.matches("input.reattach").count());
    assert!(
        !source.lines().any(|l| l.contains("ctx.patched(") && l.contains("reattach")),
        "no patch marker keys the hand-over: a run's shape comes from its input, which an execution that began before it never carries"
    );
}

#[test]
fn an_approval_stands_until_another_approval_row_follows_it() {
    let row = |kind: &str, status: Option<&str>| ActivityRow {
        id: 1,
        task_id: "t".to_owned(),
        kind: kind.to_owned(),
        round: Some(1),
        started_at: String::new(),
        elapsed_s: Some(0.0),
        tokens: None,
        turns: None,
        status: status.map(str::to_owned),
        result: None,
        attempts: None,
        reason: None,
        attempt: None,
    };
    assert!(!approval_stands(&[]));
    assert!(approval_stands(&[row("approval", Some("approved")), row("rebase", Some("error"))]), "a failed landing step after the approval does not withdraw it");
    assert!(!approval_stands(&[row("approval", Some("approved")), row("approval", None)]), "a later open wait is not an approval");
    assert!(!approval_stands(&[row("approval", Some("continued"))]));
}
