use std::time::Duration;

use super::*;

const ASK_EVENTS: usize = 3;
const TIMER_EVENTS: usize = 2;
const MARKER_EVENTS: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Ask,
    Queued,
    Wait,
    Taken,
    Pause,
}

struct FakeLatch {
    patched: bool,
    free_at_ask: usize,
    wait_for: Duration,
    ask_fails: Option<&'static str>,
    wait_fails: Option<&'static str>,
    steps: Vec<Step>,
    clock: Duration,
    state: (&'static str, String),
    queued: bool,
}

impl FakeLatch {
    fn new(patched: bool) -> FakeLatch {
        FakeLatch { patched, free_at_ask: usize::MAX, wait_for: Duration::ZERO, ask_fails: None, wait_fails: None, steps: Vec::new(), clock: Duration::ZERO, state: ("running", "round 1".into()), queued: false }
    }

    fn count(&self, step: Step) -> usize {
        self.steps.iter().filter(|s| **s == step).count()
    }

    fn history_events(&self) -> usize {
        ASK_EVENTS * self.count(Step::Ask) + ASK_EVENTS * self.count(Step::Wait) + TIMER_EVENTS * self.count(Step::Pause) + MARKER_EVENTS * (self.count(Step::Queued) + self.count(Step::Taken))
    }
}

impl SlotLatch for FakeLatch {
    async fn ask_slot(&mut self, _task: &str, _round: i64) -> SlotAsk {
        self.steps.push(Step::Ask);
        if let Some(m) = self.ask_fails.take() {
            return SlotAsk::Failed(Cancelled { during: "run_agent".into(), reason: m.to_owned() });
        }
        if self.count(Step::Ask) >= self.free_at_ask {
            SlotAsk::Started { waited: self.queued }
        } else {
            SlotAsk::Queued("2 running, at most 2; 1st in line".into())
        }
    }

    async fn wait_slot(&mut self, _task: &str, _round: i64) -> SlotAsk {
        self.steps.push(Step::Wait);
        self.clock += self.wait_for;
        if let Some(m) = self.wait_fails.take() {
            return SlotAsk::Failed(Cancelled { during: "run_agent".into(), reason: m.to_owned() });
        }
        SlotAsk::Started { waited: true }
    }

    async fn pause_slot(&mut self) -> Result<(), Cancelled> {
        self.steps.push(Step::Pause);
        self.clock += Duration::from_secs(ROUND_SLOT_POLL_S);
        Ok(())
    }

    fn slot_wait_patched(&self) -> bool {
        self.patched
    }

    fn slot_before(&self) -> (&'static str, String) {
        (self.state.0, self.state.1.clone())
    }

    fn slot_queued(&mut self, reason: &str) {
        self.steps.push(Step::Queued);
        self.state = ("queued", reason.to_owned());
        self.queued = true;
    }

    fn slot_taken(&mut self, state: &'static str, detail: &str) {
        self.steps.push(Step::Taken);
        self.state = (state, detail.to_owned());
    }
}

#[tokio::test]
async fn a_wait_for_a_slot_writes_a_fixed_number_of_history_events_whatever_its_length() {
    let hours = [0u64, 10 * 60, 3 * 3600, 26 * 3600, 30 * 24 * 3600];
    let mut events = Vec::new();
    for seconds in hours {
        let mut latch = FakeLatch::new(true);
        latch.free_at_ask = 2;
        latch.wait_for = Duration::from_secs(seconds);
        await_slot_on(&mut latch, "261222-OZ54", 1).await.unwrap();
        assert_eq!(latch.steps, vec![Step::Ask, Step::Queued, Step::Wait, Step::Taken], "one ask, one queued marker, one wait, one restore: {:?}", latch.steps);
        assert_eq!(latch.state, ("running", "round 1".to_owned()), "the round's state is restored when the slot is taken: {:?}", latch.state);
        assert_eq!(latch.clock, Duration::from_secs(seconds), "the wait is as long as the queue holds it");
        events.push((seconds, latch.history_events()));
    }
    for (seconds, n) in &events {
        assert_eq!(*n, 8, "a wait of {seconds} s writes {n} history events: the count must not grow with the wait ({events:?})");
    }
    assert_eq!(events.iter().map(|(_, n)| *n).collect::<Vec<_>>(), vec![8; hours.len()]);
}

#[tokio::test]
async fn the_loop_an_execution_from_before_the_marker_keeps_is_the_one_that_died_of_its_history() {
    let mut events = Vec::new();
    for seconds in [10 * 60u64, 3 * 3600] {
        let mut latch = FakeLatch::new(false);
        latch.free_at_ask = (seconds / ROUND_SLOT_POLL_S) as usize + 1;
        await_slot_on(&mut latch, "261222-OZ54", 1).await.unwrap();
        assert_eq!(latch.count(Step::Wait), 0, "an execution that began before the marker never schedules the wait activity (its history has no such command to replay)");
        assert_eq!(latch.count(Step::Pause), (seconds / ROUND_SLOT_POLL_S) as usize, "it keeps its activity-and-timer poll");
        events.push(latch.history_events());
    }
    assert!(events[1] - events[0] >= 25_000, "the old loop wrote about five events every {} s: {events:?}", ROUND_SLOT_POLL_S);
}

#[tokio::test]
async fn a_slot_free_at_the_first_ask_starts_the_round_without_a_wait() {
    let mut latch = FakeLatch::new(true);
    latch.free_at_ask = 1;
    await_slot_on(&mut latch, "261222-OZ54", 1).await.unwrap();
    assert_eq!(latch.steps, vec![Step::Ask], "{:?}", latch.steps);
    assert_eq!(latch.state, ("running", "round 1".to_owned()), "nothing was set to queued, so nothing is restored");
    assert_eq!(latch.history_events(), ASK_EVENTS);
}

#[tokio::test]
async fn a_queued_task_that_outlives_the_old_three_hour_mark_still_starts_its_round() {
    let mut latch = FakeLatch::new(true);
    latch.free_at_ask = 2;
    latch.wait_for = Duration::from_secs(5 * 60 * 60);
    await_slot_on(&mut latch, "261222-OZ54", 1).await.unwrap();
    assert!(latch.clock > Duration::from_secs(3 * 60 * 60), "the task waited {:?} and still took the slot", latch.clock);
    assert_eq!(latch.state, ("running", "round 1".to_owned()), "{:?}", latch.state);
    assert_eq!(latch.history_events(), 8, "five hours in the queue cost what ten minutes cost");
}

#[tokio::test]
async fn a_failed_wait_cancels_the_task_with_the_reason_and_leaves_it_queued() {
    let mut latch = FakeLatch::new(true);
    latch.free_at_ask = 2;
    latch.wait_fails = Some("waiting for a round slot was cancelled: cancelled");
    let err = await_slot_on(&mut latch, "261222-OZ54", 1).await.unwrap_err();
    assert_eq!((err.during.as_str(), err.reason.as_str()), ("run_agent", "waiting for a round slot was cancelled: cancelled"));
    assert_eq!(latch.steps, vec![Step::Ask, Step::Queued, Step::Wait], "{:?}", latch.steps);
    assert_eq!(latch.state.0, "queued", "the task ends queued, as before the change");

    let mut latch = FakeLatch::new(true);
    latch.ask_fails = Some("cannot wait for a round slot: database is locked");
    let err = await_slot_on(&mut latch, "261222-OZ54", 1).await.unwrap_err();
    assert_eq!(err.reason, "cannot wait for a round slot: database is locked");
    assert_eq!(latch.steps, vec![Step::Ask], "{:?}", latch.steps);
}
