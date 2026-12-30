use super::*;

#[derive(Debug)]
pub(crate) enum SlotAsk {
    Started { waited: bool },
    Queued(String),
    Failed(Cancelled),
}

#[allow(async_fn_in_trait)]
pub(crate) trait SlotLatch {
    async fn ask_slot(&mut self, task: &str, round: i64) -> SlotAsk;
    async fn wait_slot(&mut self, task: &str, round: i64) -> SlotAsk;
    async fn pause_slot(&mut self) -> Result<(), Cancelled>;
    fn slot_wait_patched(&self) -> bool;
    fn slot_before(&self) -> (&'static str, String);
    fn slot_queued(&mut self, reason: &str);
    fn slot_taken(&mut self, state: &'static str, detail: &str);
}

pub(crate) async fn await_slot_on<L: SlotLatch>(latch: &mut L, task: &str, round: i64) -> Result<(), Cancelled> {
    loop {
        let (state, detail) = latch.slot_before();
        match latch.ask_slot(task, round).await {
            SlotAsk::Started { waited } => {
                if waited {
                    latch.slot_taken(state, &detail);
                }
                return Ok(());
            }
            SlotAsk::Queued(reason) => latch.slot_queued(&reason),
            SlotAsk::Failed(c) => return Err(c),
        }
        if latch.slot_wait_patched() {
            return match latch.wait_slot(task, round).await {
                SlotAsk::Started { .. } => {
                    latch.slot_taken(state, &detail);
                    Ok(())
                }
                SlotAsk::Queued(_) => Err(Cancelled { during: "run_agent".into(), reason: "the slot wait ended without a slot".to_owned() }),
                SlotAsk::Failed(c) => Err(c),
            };
        }
        latch.pause_slot().await?;
    }
}

fn slot_ask(out: Result<RoundSlotOut, ActivityExecutionError>) -> SlotAsk {
    match out {
        Ok(s) if s.started => SlotAsk::Started { waited: s.waited },
        Ok(s) => SlotAsk::Queued(s.reason),
        Err(ActivityExecutionError::Cancelled(e)) => SlotAsk::Failed(Cancelled { during: "run_agent".into(), reason: format!("waiting for a round slot was cancelled: {e}") }),
        Err(e) => SlotAsk::Failed(Cancelled { during: "run_agent".into(), reason: format!("cannot wait for a round slot: {}", activity_message(&e)) }),
    }
}

pub(crate) struct QuickdevSlotLatch<'a> {
    pub(crate) ctx: &'a mut WorkflowContext<Quickdev>,
}

impl SlotLatch for QuickdevSlotLatch<'_> {
    async fn ask_slot(&mut self, task: &str, round: i64) -> SlotAsk {
        slot_ask(
            self.ctx
                .execute_activity(
                    Acts::round_slot,
                    RoundSlotIn { task: task.to_owned(), round },
                    quick_options(),
                )
                .await,
        )
    }

    async fn wait_slot(&mut self, task: &str, round: i64) -> SlotAsk {
        slot_ask(
            self.ctx
                .execute_activity(
                    Acts::round_slot_wait,
                    RoundSlotIn { task: task.to_owned(), round },
                    slot_wait_options(),
                )
                .await,
        )
    }

    async fn pause_slot(&mut self) -> Result<(), Cancelled> {
        match self.ctx.timer(Duration::from_secs(ROUND_SLOT_POLL_S)).await {
            TimerResult::Fired => Ok(()),
            TimerResult::Cancelled => Err(Cancelled { during: "run_agent".into(), reason: "cancelled while waiting for a round slot".to_owned() }),
        }
    }

    fn slot_wait_patched(&self) -> bool {
        self.ctx.patched(PATCH_SLOT_WAIT)
    }

    fn slot_before(&self) -> (&'static str, String) {
        self.ctx.state(|s| (s.state, s.detail.clone()))
    }

    fn slot_queued(&mut self, reason: &str) {
        Quickdev::set_slot(self.ctx, "queued", reason);
    }

    fn slot_taken(&mut self, state: &'static str, detail: &str) {
        Quickdev::set(self.ctx, state, detail);
    }
}

pub(crate) struct MergeSlotLatch<'a> {
    pub(crate) ctx: &'a mut WorkflowContext<Merge>,
}

impl SlotLatch for MergeSlotLatch<'_> {
    async fn ask_slot(&mut self, task: &str, round: i64) -> SlotAsk {
        slot_ask(
            self.ctx
                .execute_activity(
                    Acts::round_slot,
                    RoundSlotIn { task: task.to_owned(), round },
                    quick_options(),
                )
                .await,
        )
    }

    async fn wait_slot(&mut self, task: &str, round: i64) -> SlotAsk {
        slot_ask(
            self.ctx
                .execute_activity(
                    Acts::round_slot_wait,
                    RoundSlotIn { task: task.to_owned(), round },
                    slot_wait_options(),
                )
                .await,
        )
    }

    async fn pause_slot(&mut self) -> Result<(), Cancelled> {
        match self.ctx.timer(Duration::from_secs(ROUND_SLOT_POLL_S)).await {
            TimerResult::Fired => Ok(()),
            TimerResult::Cancelled => Err(Cancelled { during: "run_agent".into(), reason: "cancelled while waiting for a round slot".to_owned() }),
        }
    }

    fn slot_wait_patched(&self) -> bool {
        self.ctx.patched(PATCH_MERGE_SLOT_WAIT)
    }

    fn slot_before(&self) -> (&'static str, String) {
        self.ctx.state(|s| (s.state, s.detail.clone()))
    }

    fn slot_queued(&mut self, reason: &str) {
        Merge::set(self.ctx, "queued", reason);
    }

    fn slot_taken(&mut self, state: &'static str, detail: &str) {
        Merge::set(self.ctx, state, detail);
    }
}
