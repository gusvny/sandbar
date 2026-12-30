use super::*;
use crate::store::TaskRow;
use async_trait::async_trait;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

const OPENED_BEYOND_EVERY_TEST_CLOCK: &str = "2999-01-01T00:00:00Z";
const OVER_THE_REOPEN_THRESHOLD: i64 = 87_000;

#[derive(Default)]
struct Recording {
    rounds: Arc<Mutex<Vec<(String, String, Value)>>>,
    busy: Arc<Mutex<BTreeSet<String>>>,
    refused: Arc<Mutex<BTreeSet<String>>>,
    handovers: Arc<Mutex<Vec<(String, String)>>>,
    opened: Arc<Mutex<Vec<(String, String)>>>,
}

#[async_trait]
impl RoundSink for Recording {
    async fn is_busy(&self, session_id: &str) -> bool {
        self.busy.lock().unwrap().contains(session_id)
    }
    async fn deliver(&self, session: &SessionRow, text: String) -> Result<(), String> {
        self.deliver_wake(session, text, Value::Null).await
    }
    async fn deliver_wake(&self, session: &SessionRow, text: String, source: Value) -> Result<(), String> {
        if self.refused.lock().unwrap().contains(&session.id) {
            return Err("the round could not start".into());
        }
        self.rounds.lock().unwrap().push((session.id.clone(), text, source));
        Ok(())
    }
    async fn write_line(&self, _session: &SessionRow, _text: String) -> Result<(), String> {
        Ok(())
    }
    async fn hand_over(&self, session: &SessionRow, message: &str) -> Result<String, String> {
        self.handovers.lock().unwrap().push((session.id.clone(), message.to_owned()));
        Ok("The suite is green; nothing of mine is open.".to_owned())
    }
    async fn open_with(&self, session: &SessionRow, opening: &str) -> Result<(), String> {
        self.opened.lock().unwrap().push((session.id.clone(), opening.to_owned()));
        Ok(())
    }
}

impl Recording {
    fn texts(&self) -> Vec<String> {
        self.rounds.lock().unwrap().iter().map(|(_, text, _)| text.clone()).collect()
    }
    fn sources(&self) -> Vec<(String, Value)> {
        self.rounds.lock().unwrap().iter().map(|(id, _, source)| (id.clone(), source.clone())).collect()
    }
    fn handovers(&self) -> Vec<(String, String)> {
        self.handovers.lock().unwrap().clone()
    }
    fn opened(&self) -> Vec<(String, String)> {
        self.opened.lock().unwrap().clone()
    }
}

fn at(s: &str) -> DateTime<Utc> {
    parse_at(s).unwrap()
}

fn bot_at(store: &Store, id: &str, project: &str, name: &str, opened: &str) -> SessionRow {
    let s = SessionRow {
        id: id.into(),
        project: project.into(),
        role: "bot".into(),
        title: name.into(),
        model: "m".into(),
        thinking: "medium".into(),
        permission: "workspace-write".into(),
        history_window: None,
        history_refresh: None,
        ended_reason: None,
        reopened_as: None,
        handover: None,
        bot_goal_at: None,
        created_at: opened.into(),
        ended_at: None,
        agent_session: None,
        gateway_token_id: None,
        kind: "bot".into(),
        path: None,
        bot_name: Some(name.into()),
        bot_goal: Some("watch".into()),
        api_token_hash: None,
    };
    store.insert_session(&s).unwrap();
    s
}

fn bot(store: &Store, id: &str, project: &str, name: &str) -> SessionRow {
    bot_at(store, id, project, name, OPENED_BEYOND_EVERY_TEST_CLOCK)
}

fn last_call_of(store: &Store, session: &SessionRow, tokens: i64) {
    store
        .insert_session_message(&SessionMessageRow {
            id: 0,
            session_id: session.id.clone(),
            at: session.created_at.clone(),
            role: "assistant".into(),
            text: "the suite is green".into(),
            source: None,
            model: None,
            status: Some("done".into()),
            usage: Some(json!({"input": tokens, "output": 10, "cached": 0})),
            turns: Some(1),
            context: None,
            meter: None,
            history_cap: None,
            history_dropped: None,
            attachments: None,
            tool_calls: None,
            permission: None,
        })
        .unwrap();
}

fn task(store: &Store, id: &str, project: &str, owner: Option<&str>) {
    let branch = owner.map_or_else(|| "main".to_owned(), crate::types::bot_branch);
    owned(store, id, project, owner, "quickdev", &branch);
}

fn ticket(store: &Store, id: &str, project: &str, owner: Option<&str>) {
    owned(store, id, project, owner, crate::types::MERGE_WORKFLOW_NAME, "main");
}

fn owned(store: &Store, id: &str, project: &str, owner: Option<&str>, workflow: &str, branch: &str) {
    store
        .insert_task(&TaskRow {
            id: id.into(),
            project: project.into(),
            created_by: owner.unwrap_or("host").into(),
            owner: owner.map(str::to_owned),
            created_at: fmt_at(at("2026-12-04T00:00:00Z")),
            tags: json!([]),
            title: id.into(),
            desc: "d".into(),
            spec_files: json!([]),
            model_overrides: json!({}),
            workflow: workflow.into(),
            workflow_id: None,
            worktrees: json!([{"repo": "app", "branch": branch, "base_commit": "b", "commit": null}]),
            rounds: 0,
            close_state: None,
            modified_at: fmt_at(at("2026-12-04T00:00:00Z")),
            interrupts: 0,
            bases: json!({}),
        })
        .unwrap();
}

fn activity(store: &Store, task: &str, kind: &str, status: Option<&str>) -> i64 {
    let id = store.start_activity(task, kind, Some(1)).unwrap();
    if let Some(s) = status {
        store.finish_activity(id, 0.1, s, None, None).unwrap();
    }
    id
}

fn stopped_round(store: &Store, task: &str) -> i64 {
    activity(store, task, "agent", Some("failed"));
    activity(store, task, "approval", None)
}

fn approval_wait(store: &Store, task: &str) -> i64 {
    activity(store, task, "agent", Some("done"));
    activity(store, task, "review", Some("done"));
    activity(store, task, "approval", None)
}

fn rebase_conflict(store: &Store, task: &str) -> i64 {
    activity(store, task, "agent", Some("done"));
    activity(store, task, "rebase", Some("conflict"));
    activity(store, task, "approval", None)
}

fn red_candidate_at_the_fix_limit(store: &Store, task: &str) -> i64 {
    activity(store, task, "rebase", Some("rebased"));
    activity(store, task, "verify:tests", Some("red"));
    activity(store, task, "approval", None)
}

fn fix_task_handed_back(store: &Store, task: &str) -> i64 {
    store.finish_activity(red_candidate_at_the_fix_limit(store, task), 0.1, "continued", None, None).unwrap();
    red_candidate_at_the_fix_limit(store, task)
}

fn ticket_rebase_conflict(store: &Store, task: &str) -> i64 {
    activity(store, task, "rebase", Some("conflict"));
    activity(store, task, "agent", Some("failed"));
    activity(store, task, "approval", None)
}

fn green_candidate(store: &Store, task: &str) -> i64 {
    activity(store, task, "rebase", Some("rebased"));
    activity(store, task, "verify:tests", Some("green"));
    activity(store, task, "approval", None)
}

fn turn(store: &Store, session: &str, at: &str, source: Option<Value>, role: &str) {
    store
        .insert_session_message(&SessionMessageRow {
            id: 0,
            session_id: session.into(),
            at: at.into(),
            role: role.into(),
            text: "…".into(),
            source,
            model: None,
            status: None,
            usage: None,
            turns: None,
            context: None,
            history_cap: None,
            history_dropped: None,
            attachments: None,
            tool_calls: None,
            permission: None,
            meter: None,
        })
        .unwrap();
}

fn state_of(store: &Store, wait: i64) -> Option<WakeState> {
    store.scheduler_meta(&state_key(wait)).unwrap().map(|v| serde_json::from_str(&v).unwrap())
}

async fn run(store: &Store, now: &str, sink: &Recording) -> WakeReport {
    tick(store, at(now), sink).await.unwrap()
}

#[test]
fn the_backoff_doubles_from_a_minute_and_stays_at_an_hour() {
    let minutes = |count: i64| backoff(count).num_minutes();
    assert_eq!((minutes(0), minutes(1), minutes(2), minutes(3), minutes(4)), (1, 1, 2, 4, 8));
    assert_eq!((minutes(5), minutes(6), minutes(7), minutes(8), minutes(40)), (16, 32, 60, 60, 60));
}

#[test]
fn a_wait_read_from_the_rows_wakes_the_owner_only_where_continue_is_the_way_on() {
    let store = Store::open(&crate::test_dir("owner-wake-kinds")).unwrap();
    for (id, make) in [("261221-r0uN", stopped_round as fn(&Store, &str) -> i64), ("261221-rEbA", rebase_conflict), ("261221-rEdL", red_candidate_at_the_fix_limit), ("261221-aPrV", approval_wait)] {
        task(&store, id, "p", Some("heron"));
        let _ = make(&store, id);
    }
    for id in ["261221-r0uN", "261221-rEbA", "261221-rEdL", "261221-aPrV"] {
        let acts = store.activities_of(id).unwrap();
        let waiting = waiting_for_the_owner(&acts, "quickdev");
        if id == "261221-aPrV" {
            assert_eq!(waiting, None, "the landing approval waits for a person, not for the bot");
        } else {
            assert!(waiting.is_some_and(|s| s.contains("continue")), "{id}: {waiting:?}");
        }
    }
    let bare = Store::open(&crate::test_dir("owner-wake-kinds-2")).unwrap();
    task(&bare, "261221-rUnN", "p", Some("heron"));
    activity(&bare, "261221-rUnN", "agent", None);
    assert_eq!(waiting_for_the_owner(&bare.activities_of("261221-rUnN").unwrap(), "quickdev"), None, "a running task waits for nobody");
}

#[test]
fn on_a_merge_ticket_only_the_rebase_conflict_is_a_wait_for_the_owner() {
    let store = Store::open(&crate::test_dir("owner-wake-ticket-kinds")).unwrap();
    let unrounded = |store: &Store, id: &str| {
        activity(store, id, "rebase", Some("conflict"));
        activity(store, id, "approval", None)
    };
    for (id, make) in [
        ("261221-mRbC", ticket_rebase_conflict as fn(&Store, &str) -> i64),
        ("261221-mRb2", unrounded),
        ("261221-mErG", red_candidate_at_the_fix_limit),
        ("261221-mFiX", fix_task_handed_back),
        ("261221-mApR", green_candidate),
        ("261221-r0uT", stopped_round),
    ] {
        ticket(&store, id, "p", Some("heron"));
        let _ = make(&store, id);
    }
    for id in ["261221-mRbC", "261221-mRb2", "261221-mErG", "261221-mFiX", "261221-mApR", "261221-r0uT"] {
        let waiting = waiting_for_the_owner(&store.activities_of(id).unwrap(), crate::types::MERGE_WORKFLOW_NAME);
        if id.starts_with("261221-mRb") {
            assert_eq!(waiting, Some(TICKET_REBASE), "{id}: the one wait of a ticket the bot may finish itself");
        } else {
            assert_eq!(waiting, None, "{id}: every other wait of a ticket waits for a person");
        }
    }
}

#[tokio::test]
async fn a_merge_ticket_wakes_its_keeper_for_its_rebase_conflict_and_for_no_wait_that_is_a_person_s() {
    let store = Store::open(&crate::test_dir("owner-wake-merge")).unwrap();
    let heron = bot(&store, "261221-s001", "p", "heron");
    ticket(&store, "261221-mErG", "p", Some("heron"));
    let limit = red_candidate_at_the_fix_limit(&store, "261221-mErG");
    ticket(&store, "261221-mFiX", "p", Some("heron"));
    let handed = fix_task_handed_back(&store, "261221-mFiX");
    ticket(&store, "261221-mApR", "p", Some("heron"));
    let persons = green_candidate(&store, "261221-mApR");
    ticket(&store, "261221-mRbC", "p", Some("heron"));
    let conflict = ticket_rebase_conflict(&store, "261221-mRbC");
    task(&store, "261221-rEdT", "p", Some("heron"));
    let task_red = red_candidate_at_the_fix_limit(&store, "261221-rEdT");
    let sink = Recording::default();

    let report = run(&store, "2026-12-21T05:08:00Z", &sink).await;
    assert_eq!(report, WakeReport { woken: 2, ..Default::default() }, "one round to heron carrying two waits: the ticket's rebase and its task's red landing, no wait of the ticket that is a person's: {report:?}");
    assert_eq!(sink.sources(), vec![(heron.id.clone(), source(&[conflict, task_red]))], "the lines went in the order of the waits");
    assert_eq!(
        sink.texts(),
        vec![format!(
            "📋 261221-mRbC stopped and waits: {TICKET_REBASE}\n📋 261221-rEdT stopped and waits: a verification is still red after the landing; continue runs one more round from the worktree as it is kept\n{PROMPT}"
        )]
    );
    for wait in [limit, handed, persons] {
        assert_eq!(state_of(&store, wait), None, "a ticket's wait for a person keeps no owner-wake state");
    }
    assert_eq!(state_of(&store, conflict), Some(WakeState { at: "2026-12-21T05:08:00Z".into(), count: 1 }));

    let again = run(&store, "2026-12-21T05:09:00Z", &sink).await;
    assert_eq!(again, WakeReport { woken: 2, ..Default::default() }, "both still stand a minute later: the keeper is woken again, the ticket's conflict as a task's wait");
    assert_eq!(sink.texts().len(), 2, "one round per tick");
    assert!(sink.texts()[1].contains(&format!("📋 261221-mRbC stopped and waits: {TICKET_REBASE} (this is wake 2")), "{}", sink.texts()[1]);
    assert!(!sink.texts()[1].contains("261221-mErG") && !sink.texts()[1].contains("261221-mFiX") && !sink.texts()[1].contains("261221-mApR"), "still nothing of the person's waits: {}", sink.texts()[1]);
}

#[tokio::test]
async fn an_owned_task_that_comes_to_wait_wakes_the_owner_s_session_with_no_subscription_present() {
    let store = Store::open(&crate::test_dir("owner-wake-first")).unwrap();
    let heron = bot(&store, "261221-s001", "p", "heron");
    task(&store, "261221-r0uN", "p", Some("heron"));
    let wait = stopped_round(&store, "261221-r0uN");
    let sink = Recording::default();
    assert!(store.subscriptions_of(&heron.id).unwrap().is_empty(), "no subscription is in between");

    let report = run(&store, "2026-12-21T05:08:00Z", &sink).await;
    assert_eq!(report, WakeReport { woken: 1, ..Default::default() }, "{report:?}");
    assert_eq!(sink.texts(), vec![format!("📋 261221-r0uN stopped and waits: its round stopped; continue runs the next round\n{PROMPT}")]);
    let (session, wake) = &sink.sources()[0];
    assert_eq!(session, &heron.id, "the owner's session is the one woken");
    assert_eq!(wake, &source(&[wait]));
    assert_eq!(wake["kind"], json!("task"), "the round may not relay a person's authority, as a task wake may not");
    assert_eq!(state_of(&store, wait), Some(WakeState { at: "2026-12-21T05:08:00Z".into(), count: 1 }));

    let again = run(&store, "2026-12-21T05:08:30Z", &sink).await;
    assert_eq!(again, WakeReport::default(), "a wake once delivered is not repeated on the next tick");
    assert_eq!(sink.texts().len(), 1);
}

#[tokio::test]
async fn a_first_wake_is_delivered_on_the_next_tick_whatever_turn_of_the_owner_came_before_it() {
    let store = Store::open(&crate::test_dir("owner-wake-first-at-once")).unwrap();
    let heron = bot(&store, "261221-s001", "p", "heron");
    turn(&store, &heron.id, "2026-12-21T05:07:50Z", None, "user");
    turn(&store, &heron.id, "2026-12-21T05:07:52Z", None, "assistant");
    task(&store, "261221-r0uN", "p", Some("heron"));
    let wait = stopped_round(&store, "261221-r0uN");
    let sink = Recording::default();

    let report = run(&store, "2026-12-21T05:08:00Z", &sink).await;
    assert_eq!(report, WakeReport { woken: 1, ..Default::default() }, "eight seconds after the owner's last turn the task waits: the next tick wakes it, with no quiet minute in front: {report:?}");
    assert_eq!(state_of(&store, wait), Some(WakeState { at: "2026-12-21T05:08:00Z".into(), count: 1 }));
    assert_eq!(run(&store, "2026-12-21T05:08:30Z", &sink).await, WakeReport::default(), "and the backoff counts from that wake");
    assert_eq!(run(&store, "2026-12-21T05:09:00Z", &sink).await.woken, 1);
    assert_eq!(sink.texts().len(), 2);
}

#[tokio::test]
async fn an_ownerless_task_another_bot_s_task_and_a_wait_for_a_person_wake_nobody() {
    let store = Store::open(&crate::test_dir("owner-wake-nobody")).unwrap();
    let heron = bot(&store, "261221-s001", "p", "heron");
    let tern = bot(&store, "261221-s002", "p", "tern");
    task(&store, "261221-n0ne", "p", None);
    stopped_round(&store, "261221-n0ne");
    task(&store, "261221-oThR", "p", Some("tern"));
    let other = stopped_round(&store, "261221-oThR");
    task(&store, "261221-aPrV", "p", Some("heron"));
    let persons = approval_wait(&store, "261221-aPrV");
    task(&store, "261221-hRn1", "p", Some("heron"));
    let conflict = rebase_conflict(&store, "261221-hRn1");
    let sink = Recording::default();

    let report = run(&store, "2026-12-21T05:08:00Z", &sink).await;
    assert_eq!(report, WakeReport { woken: 2, ..Default::default() }, "tern's task and heron's rebase conflict, nobody else: {report:?}");
    let sources = sink.sources();
    assert_eq!(sources.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), vec![heron.id.as_str(), tern.id.as_str()], "each owner once, for its own task only");
    assert_eq!(sources[0].1, source(&[conflict]), "heron is woken for its rebase conflict and for nothing else");
    assert_eq!(sources[1].1, source(&[other]), "another bot's task wakes that bot, not heron");
    assert!(sink.texts()[0].contains("261221-hRn1 stopped and waits: its landing hit a rebase conflict"), "{}", sink.texts()[0]);
    assert!(sink.texts()[1].contains("261221-oThR stopped and waits: its round stopped"), "{}", sink.texts()[1]);
    assert!(!sink.texts().iter().any(|t| t.contains("261221-n0ne") || t.contains("261221-aPrV")), "an ownerless task and a wait for a person wake nobody: {:?}", sink.texts());
    assert_eq!(state_of(&store, persons), None, "a person's wait keeps no owner-wake state");
    assert_eq!(state_of(&store, other), Some(WakeState { at: "2026-12-21T05:08:00Z".into(), count: 1 }));
}

#[tokio::test]
async fn a_busy_session_has_the_wake_queued() {
    let store = Store::open(&crate::test_dir("owner-wake-busy")).unwrap();
    let heron = bot(&store, "261221-s001", "p", "heron");
    task(&store, "261221-r0uN", "p", Some("heron"));
    let wait = stopped_round(&store, "261221-r0uN");
    let sink = Recording::default();
    sink.busy.lock().unwrap().insert(heron.id.clone());

    let report = run(&store, "2026-12-21T05:08:00Z", &sink).await;
    assert_eq!(report, WakeReport { busy: 1, ..Default::default() }, "{report:?}");
    assert!(sink.texts().is_empty(), "nothing is delivered into a session that is in a turn");
    assert_eq!(state_of(&store, wait), None, "a wake not delivered counts for nothing yet");

    sink.busy.lock().unwrap().clear();
    let report = run(&store, "2026-12-21T05:08:30Z", &sink).await;
    assert_eq!(report, WakeReport { woken: 1, ..Default::default() });
    assert_eq!(sink.texts().len(), 1, "the next tick that finds the session free delivers it");
}

#[tokio::test]
async fn a_task_still_waiting_after_the_owner_s_turn_ended_is_woken_again_on_a_later_tick_and_not_more_often_than_the_backoff_allows() {
    let store = Store::open(&crate::test_dir("owner-wake-again")).unwrap();
    let heron = bot(&store, "261221-s001", "p", "heron");
    task(&store, "261221-r0uN", "p", Some("heron"));
    let wait = stopped_round(&store, "261221-r0uN");
    let sink = Recording::default();

    assert_eq!(run(&store, "2026-12-21T05:08:00Z", &sink).await.woken, 1, "the first wake");
    let first = sink.sources()[0].1.clone();
    turn(&store, &heron.id, "2026-12-21T05:08:01Z", Some(first.clone()), "user");
    turn(&store, &heron.id, "2026-12-21T05:08:40Z", None, "assistant");

    assert_eq!(run(&store, "2026-12-21T05:08:30Z", &sink).await, WakeReport::default(), "thirty seconds on: the minute of the backoff has not passed");
    assert_eq!(run(&store, "2026-12-21T05:09:00Z", &sink).await.woken, 1, "a minute after the first wake the task still waits: woken again");
    assert_eq!(state_of(&store, wait), Some(WakeState { at: "2026-12-21T05:09:00Z".into(), count: 2 }));
    assert!(sink.texts()[1].contains("(this is wake 2: the task still waited after the last round)"), "the wake says it is one of a series: {}", sink.texts()[1]);
    let second = sink.sources()[1].1.clone();
    assert_eq!(second["waits"], json!([wait]), "every wake of the wait is the wake of that wait, so its own turn is not taken for the owner's answer");
    turn(&store, &heron.id, "2026-12-21T05:09:01Z", Some(second), "user");

    assert_eq!(run(&store, "2026-12-21T05:10:30Z", &sink).await, WakeReport::default(), "the second wake doubled the wait to two minutes");
    assert_eq!(run(&store, "2026-12-21T05:11:00Z", &sink).await.woken, 1);
    assert_eq!(run(&store, "2026-12-21T05:11:30Z", &sink).await, WakeReport::default());
    assert_eq!(run(&store, "2026-12-21T05:14:30Z", &sink).await, WakeReport::default(), "the third wake waits four minutes");
    assert_eq!(run(&store, "2026-12-21T05:15:00Z", &sink).await.woken, 1);
    assert_eq!(sink.texts().len(), 4, "four wakes in seven minutes, never two in one backoff step");
    assert_eq!(state_of(&store, wait), Some(WakeState { at: "2026-12-21T05:15:00Z".into(), count: 4 }));
}

#[tokio::test]
async fn a_turn_of_the_owner_started_by_another_route_starts_the_count_over() {
    let store = Store::open(&crate::test_dir("owner-wake-other-turn")).unwrap();
    let heron = bot(&store, "261221-s001", "p", "heron");
    task(&store, "261221-r0uN", "p", Some("heron"));
    let wait = stopped_round(&store, "261221-r0uN");
    let sink = Recording::default();
    assert_eq!(run(&store, "2026-12-21T05:08:00Z", &sink).await.woken, 1);
    turn(&store, &heron.id, "2026-12-21T05:08:01Z", Some(sink.sources()[0].1.clone()), "user");
    turn(&store, &heron.id, "2026-12-21T05:08:20Z", None, "assistant");
    turn(&store, &heron.id, "2026-12-21T05:08:40Z", Some(json!({"kind": "task", "subscription": "261221-sub1", "condition": "waiting"})), "user");
    turn(&store, &heron.id, "2026-12-21T05:08:50Z", None, "assistant");

    assert_eq!(run(&store, "2026-12-21T05:09:00Z", &sink).await, WakeReport::default(), "a turn of the owner's started after the wake, by its own subscription: no wake on its heels");
    assert_eq!(run(&store, "2026-12-21T05:09:40Z", &sink).await.woken, 1, "a minute after that turn the count starts over");
    assert_eq!(state_of(&store, wait), Some(WakeState { at: "2026-12-21T05:09:40Z".into(), count: 1 }), "the series began again at one");
}

#[tokio::test]
async fn a_wake_whose_round_could_not_start_is_tried_again_on_a_later_tick_and_keeps_no_state() {
    let store = Store::open(&crate::test_dir("owner-wake-failed")).unwrap();
    let heron = bot(&store, "261221-s001", "p", "heron");
    task(&store, "261221-r0uN", "p", Some("heron"));
    let wait = stopped_round(&store, "261221-r0uN");
    let sink = Recording::default();
    sink.refused.lock().unwrap().insert(heron.id.clone());
    let report = run(&store, "2026-12-21T05:08:00Z", &sink).await;
    assert_eq!(report, WakeReport { failed: 1, ..Default::default() }, "{report:?}");
    assert_eq!(state_of(&store, wait), None, "a wake that did not start a round is not counted");
    sink.refused.lock().unwrap().clear();
    assert_eq!(run(&store, "2026-12-21T05:08:30Z", &sink).await.woken, 1);
}

#[tokio::test]
async fn a_bot_without_a_live_session_is_opened_one_as_a_time_wake_does() {
    let store = Store::open(&crate::test_dir("owner-wake-reopen")).unwrap();
    let heron = bot_at(&store, "261221-s001", "p", "heron", "2026-12-21T04:00:00Z");
    last_call_of(&store, &heron, OVER_THE_REOPEN_THRESHOLD);
    crate::settings::Settings { bot_auto_reopen: true, ..Default::default() }.keep(&store).unwrap();
    task(&store, "261221-r0uN", "p", Some("heron"));
    let wait = stopped_round(&store, "261221-r0uN");
    let sink = Recording::default();
    let report = run(&store, "2026-12-21T05:08:00Z", &sink).await;
    assert_eq!(report.woken, 1, "{report:?}");
    assert_eq!(sink.handovers().len(), 1, "one hand-over turn, on the session whose last call is over the threshold, whatever its age");
    assert_eq!(sink.handovers()[0].0, heron.id);
    let new = store.bot_by_name("p", "heron").unwrap().unwrap();
    assert_ne!(new.id, heron.id, "the bot is its new session");
    assert_eq!(store.session(&heron.id).unwrap().unwrap().reopened_as.as_deref(), Some(new.id.as_str()));
    assert_eq!(sink.opened().len(), 1);
    assert!(sink.opened()[0].1.contains("continues session 261221-s001") && sink.opened()[0].1.contains("The suite is green; nothing of mine is open."), "the new session opens on the hand-over, as a time wake's does: {}", sink.opened()[0].1);
    assert!(sink.texts()[0].contains("261221-r0uN stopped and waits"), "and the wake is its first round: {}", sink.texts()[0]);
    assert_eq!(sink.sources()[0], (new.id.clone(), source(&[wait])), "the wake ran in the new session");
    assert_eq!(state_of(&store, wait), Some(WakeState { at: "2026-12-21T05:08:00Z".into(), count: 1 }));
}

#[tokio::test]
async fn with_the_reopen_setting_off_the_wake_runs_in_the_session_the_bot_has_and_no_session_is_opened() {
    let store = Store::open(&crate::test_dir("owner-wake-reopen-off")).unwrap();
    let heron = bot_at(&store, "261221-s001", "p", "heron", "2026-12-04T00:00:00Z");
    last_call_of(&store, &heron, OVER_THE_REOPEN_THRESHOLD);
    assert_eq!(crate::settings::Settings::load(&store), crate::settings::Settings::default(), "the setting is off unless a person turns it on");
    task(&store, "261221-r0uN", "p", Some("heron"));
    let wait = stopped_round(&store, "261221-r0uN");
    let sink = Recording::default();
    let report = run(&store, "2026-12-21T05:08:00Z", &sink).await;
    assert_eq!(report.woken, 1, "{report:?}");
    assert!(sink.handovers().is_empty() && sink.opened().is_empty(), "seventeen days old and over the threshold, with the setting off: no hand-over, no successor, as for a time wake: {:?} {:?}", sink.handovers(), sink.opened());
    assert_eq!(sink.sources(), vec![(heron.id.clone(), source(&[wait]))], "the wake runs in the session the bot has");
    let row = store.session(&heron.id).unwrap().unwrap();
    assert_eq!((row.ended_at, row.ended_reason, row.reopened_as), (None, None, None), "the session stays open");
    assert_eq!(store.bot_by_name("p", "heron").unwrap().unwrap().id, heron.id, "and no session was opened");
    assert_eq!(state_of(&store, wait), Some(WakeState { at: "2026-12-21T05:08:00Z".into(), count: 1 }));
}

#[tokio::test]
async fn an_owner_whose_session_a_person_ended_is_not_woken_and_the_state_of_a_finished_wait_is_dropped() {
    let store = Store::open(&crate::test_dir("owner-wake-ended")).unwrap();
    bot(&store, "261221-s001", "p", "heron");
    task(&store, "261221-r0uN", "p", Some("heron"));
    let wait = stopped_round(&store, "261221-r0uN");
    let tern = bot(&store, "261221-s002", "p", "tern");
    task(&store, "261221-r0uT", "p", Some("tern"));
    let kept = stopped_round(&store, "261221-r0uT");
    store.blocking().set_scheduler_meta(&state_key(wait), Some(&serde_json::to_string(&WakeState { at: "2026-12-21T05:08:00Z".into(), count: 3 }).unwrap())).await.unwrap();
    store.finish_activity(wait, 0.1, "continued", None, None).unwrap();
    let sink = Recording::default();
    let report = run(&store, "2026-12-21T05:09:00Z", &sink).await;
    assert_eq!(report, WakeReport { woken: 1, ..Default::default() }, "{report:?}");
    assert_eq!(state_of(&store, wait), None, "the wait ended: its state goes");
    assert!(state_of(&store, kept).is_some());

    assert!(store.blocking().end_session(&tern.id).await.unwrap(), "the person ends the bot");
    assert!(store.bot_by_name("p", "tern").unwrap().unwrap().ended_at.is_some(), "the person ended the bot and no successor was opened");
    task(&store, "261221-r0u2", "p", Some("tern"));
    stopped_round(&store, "261221-r0u2");
    let report = run(&store, "2026-12-21T05:09:30Z", &sink).await;
    assert_eq!(report, WakeReport { no_session: 2, ..Default::default() }, "{report:?}");
    assert_eq!(sink.texts().len(), 1, "a bot a person ended is not opened one: {:?}", sink.texts());
}

#[tokio::test]
async fn the_owner_s_last_turn_is_read_from_the_session_s_transcript() {
    let d = crate::test_dir("owner-wake-transcript");
    let store = Store::open(&d).unwrap();
    let heron = bot(&store, "261221-s001", "p", "heron");
    let workspace = d.join("ws");
    std::fs::create_dir_all(&workspace).unwrap();
    let path = d.join("transcripts").join("261221-s001.jsonl");
    sandbar_agent::transcript::create_transcript(&path, &heron.id, &workspace).await.unwrap();
    let env = sandbar_agent::transcript::transcript_fs(&workspace);
    let storage = sandbar_agent::transcript::JsonlSessionStorage::load(env, &path.to_string_lossy().into_owned(), Arc::new(sandbar_agent::transcript::SystemClock), Arc::new(sandbar_agent::transcript::DefaultIdGenerator::new())).await.unwrap();
    let session = sandbar_agent::transcript::HarnessSession::new(Arc::new(storage), None);
    let wake = source(&[7]);
    session.append_custom_entry(sandbar_agent::transcript::WAKE_ENTRY_TYPE, Some(wake.clone())).await.unwrap();
    let ms = |s: &str| at(s).timestamp_millis();
    session.append_message(rpi_agent::AgentMessage::User(rpi_ai::types::UserMessage::new(rpi_ai::types::UserContent::Text("a wake".to_owned()), ms("2026-12-21T05:08:01Z")))).await.unwrap();
    let mut answer = rpi_ai::types::AssistantMessage::empty(rpi_ai::types::Api::OpenaiCompletions, "sandbar-gateway", "m", ms("2026-12-21T05:08:02Z"));
    answer.content = vec![rpi_ai::types::Content::text("done")];
    session.append_message(rpi_agent::AgentMessage::Assistant(Box::new(answer))).await.unwrap();
    session.append_message(rpi_agent::AgentMessage::User(rpi_ai::types::UserMessage::new(rpi_ai::types::UserContent::Text("a person's words".to_owned()), ms("2026-12-21T05:08:40Z")))).await.unwrap();
    store.blocking().set_session_path(&heron.id, &path.to_string_lossy()).await.unwrap();
    let with_path = store.session(&heron.id).unwrap().unwrap();
    assert_eq!(with_path.path.as_deref(), Some(path.to_string_lossy().as_ref()));

    let last = last_turn(&store, &with_path).await.unwrap().expect("a turn was started");
    assert_eq!((last.role.as_str(), last.text.as_str(), last.source.as_ref()), ("user", "a person's words", None), "the last user row is the last turn, and it was not the wake's own");
    let own = SessionMessageRow { source: Some(wake), at: last.at.clone(), ..last };
    assert_eq!(next_wake(None, Some(&own), 7), (None, 1), "a wait never woken is due at once, whatever turn of the owner's came before it");
    assert_eq!(next_wake(None, None, 7), (None, 1));
    let woken = WakeState { at: fmt_at(at("2026-12-21T05:08:00Z")), count: 1 };
    assert_eq!(next_wake(Some(&woken), Some(&own), 7), (Some(at("2026-12-21T05:09:00Z")), 2), "the wake's own turn leaves the backoff to count from the wake");
    assert_eq!(next_wake(Some(&woken), Some(&own), 8), (Some(at("2026-12-21T05:09:40Z")), 1), "a wake of another wait is a turn of the owner's: the count starts over from it");
}
