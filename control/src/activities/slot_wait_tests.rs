use std::time::{Duration, Instant};

use super::*;
use crate::activities::slot_wait::{Pause, SLOT_WAIT_PACING, SlotWaitEnd, SlotWaitHost, SlotWaitPacing, TaskGone, still_open, wait_for_slot};

fn tmp(tag: &str) -> Store {
    let d = crate::test_dir(tag);
    let _ = std::fs::remove_dir_all(&d);
    Store::open(&d).unwrap()
}

fn put(s: &Store, id: &str) {
    s.insert_task(&crate::store::TaskRow {
        id: id.into(), project: "p".into(), created_by: "host".into(), owner: Some("nightwatch".into()),
        created_at: crate::store::now(), tags: serde_json::json!([]), title: id.into(), desc: String::new(),
        spec_files: serde_json::json!([]), model_overrides: serde_json::json!({}), workflow: "quickdev".into(),
        workflow_id: None, worktrees: serde_json::json!([]), rounds: 0, close_state: None, modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
    }).unwrap();
}

struct QueueHost<'a> {
    store: &'a Store,
    task: &'static str,
    polls: Vec<Instant>,
    beats: usize,
    cancel_at: Option<usize>,
}

impl SlotWaitHost for QueueHost<'_> {
    async fn beat(&mut self) {
        self.beats += 1;
    }

    async fn ask(&mut self) -> anyhow::Result<RoundSlotOut> {
        self.polls.push(Instant::now());
        still_open(self.store, self.task).await?;
        Ok(self.store.blocking().round_slot(self.task, "p", "nightwatch", 1, 1).await?)
    }

    async fn pause(&mut self, poll: Duration) -> Pause {
        if self.cancel_at == Some(self.polls.len()) {
            return Pause::Cancelled;
        }
        tokio::time::sleep(poll).await;
        Pause::Ticked
    }
}

struct ClockHost {
    clock: Duration,
    free_at: Duration,
    polls: usize,
    beats: usize,
}

impl SlotWaitHost for ClockHost {
    async fn beat(&mut self) {
        self.beats += 1;
    }

    async fn ask(&mut self) -> anyhow::Result<RoundSlotOut> {
        self.polls += 1;
        Ok(RoundSlotOut { started: self.clock >= self.free_at, waited: true, running: 0, max: 1, reason: "1 running, at most 1; 1st in line".into(), place: 1, since: Some("then".into()) })
    }

    async fn pause(&mut self, poll: Duration) -> Pause {
        self.clock += poll;
        Pause::Ticked
    }
}

#[tokio::test]
async fn a_freed_slot_wakes_the_waiting_task_within_a_few_polls() {
    let s = tmp("slot-wait-prompt");
    put(&s, "t0");
    put(&s, "t1");
    let mut host = QueueHost { store: &s, task: "t1", polls: Vec::new(), beats: 0, cancel_at: None };
    let (out, closed) = tokio::join!(
        wait_for_slot(&mut host, SlotWaitPacing { poll: Duration::from_millis(5) }),
        async {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let freed = Instant::now();
            s.blocking().close_task("t0", "completed", 1).await.map(|_| freed)
        }
    );
    let freed = closed.unwrap();
    let out = out.unwrap();
    assert!(out.started && out.waited, "the waiting task takes the freed slot: {out:?}");
    let woke = host.polls.iter().filter(|t| **t > freed).count();
    let taken = host.polls.last().unwrap().duration_since(freed).as_millis();
    assert!(woke <= 3, "the task asks at most {woke} times after the slot frees before it starts");
    assert!(taken < 1_000, "the wait ends within a second of the freed slot (took {taken} ms; the poll is 5 ms here, {} s in the worker)", SLOT_WAIT_PACING.poll.as_secs());
    let slot_rows: Vec<String> = s.activities_of("t1").unwrap().into_iter().filter(|a| a.kind == "slot").map(|a| a.status.unwrap_or_default()).collect();
    assert_eq!(slot_rows, vec!["started"], "one wait row, closed by its own start: {slot_rows:?}");
    assert_eq!(host.beats, host.polls.len(), "the wait records a heartbeat at every poll, so the {} s heartbeat timeout is never in sight", crate::types::HEARTBEAT_TIMEOUT_S);
    let _ = std::fs::remove_dir_all(crate::test_dir("slot-wait-prompt"));
}

#[tokio::test]
async fn a_queued_task_that_outlives_the_old_three_hour_mark_still_starts_its_round() {
    let free_at = Duration::from_secs(5 * 60 * 60);
    let mut host = ClockHost { clock: Duration::ZERO, free_at, polls: 0, beats: 0 };
    let started = Instant::now();
    let out = wait_for_slot(&mut host, SLOT_WAIT_PACING).await.unwrap();
    assert!(out.started, "the wait ends only with the slot: {out:?}");
    assert!(host.clock >= free_at, "the wait lasted the whole {} h of simulated queueing and gave up at no point: {:?}", free_at.as_secs() / 3600, host.clock);
    let polls = (free_at.as_secs() / SLOT_WAIT_PACING.poll.as_secs() + 1) as usize;
    assert_eq!(host.polls, polls, "one poll every {} s for five hours, in {:?} of real time", SLOT_WAIT_PACING.poll.as_secs(), started.elapsed());
    assert_eq!(host.beats, host.polls, "a heartbeat per poll");
}

#[tokio::test]
async fn a_cancel_during_the_pause_ends_the_wait_as_cancelled() {
    let s = tmp("slot-wait-cancel");
    put(&s, "t0");
    put(&s, "t1");
    let mut host = QueueHost { store: &s, task: "t1", polls: Vec::new(), beats: 0, cancel_at: Some(3) };
    let out = wait_for_slot(&mut host, SlotWaitPacing { poll: Duration::from_millis(5) }).await;
    assert!(matches!(out, Err(SlotWaitEnd::Cancelled)), "{out:?}");
    assert_eq!(host.polls.len(), 3, "the cancel reaches the wait at its next pause");
    let _ = std::fs::remove_dir_all(crate::test_dir("slot-wait-cancel"));
}

#[tokio::test]
async fn a_task_closed_while_it_waits_ends_the_wait_as_gone() {
    let s = tmp("slot-wait-gone");
    put(&s, "t0");
    put(&s, "t1");
    let mut host = QueueHost { store: &s, task: "t1", polls: Vec::new(), beats: 0, cancel_at: None };
    let (out, closed) = tokio::join!(
        wait_for_slot(&mut host, SlotWaitPacing { poll: Duration::from_millis(5) }),
        async {
            tokio::time::sleep(Duration::from_millis(40)).await;
            s.blocking().close_task("t1", "canceled", 0).await
        }
    );
    closed.unwrap();
    assert!(matches!(out, Err(SlotWaitEnd::Gone(ref task)) if task == "t1"), "{out:?}");
    let _ = std::fs::remove_dir_all(crate::test_dir("slot-wait-gone"));
}

#[tokio::test]
async fn a_failing_ask_ends_the_wait_with_its_error_and_a_gone_task_is_told_apart() {
    struct Failing(Option<anyhow::Error>);
    impl SlotWaitHost for Failing {
        async fn beat(&mut self) {}
        async fn ask(&mut self) -> anyhow::Result<RoundSlotOut> {
            Err(self.0.take().unwrap_or_else(|| anyhow::anyhow!("database is locked")))
        }
        async fn pause(&mut self, _poll: Duration) -> Pause {
            Pause::Ticked
        }
    }
    let out = wait_for_slot(&mut Failing(None), SLOT_WAIT_PACING).await;
    assert!(matches!(out, Err(SlotWaitEnd::Failed(ref e)) if e.to_string() == "database is locked"), "{out:?}");
    let out = wait_for_slot(&mut Failing(Some(TaskGone("t9".into()).into())), SLOT_WAIT_PACING).await;
    assert!(matches!(out, Err(SlotWaitEnd::Gone(ref task)) if task == "t9"), "{out:?}");
}

#[tokio::test]
async fn a_task_that_is_missing_or_closed_is_gone() {
    let s = tmp("slot-wait-open");
    put(&s, "t1");
    assert!(still_open(&s, "t1").await.is_ok());
    let missing = still_open(&s, "t0").await.unwrap_err();
    assert_eq!(missing.downcast_ref::<TaskGone>(), Some(&TaskGone("t0".into())), "{missing:#}");
    s.close_task("t1", "canceled", 0).unwrap();
    let closed = still_open(&s, "t1").await.unwrap_err();
    assert_eq!(closed.downcast_ref::<TaskGone>(), Some(&TaskGone("t1".into())), "{closed:#}");
    let _ = std::fs::remove_dir_all(crate::test_dir("slot-wait-open"));
}
