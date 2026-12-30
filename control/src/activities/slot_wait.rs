use std::collections::BTreeMap;
use std::time::Duration;

use super::*;

pub const SLOT_WAIT_REFUSED: &str = "slot-wait-refused";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotWaitPacing {
    pub poll: Duration,
}

pub const SLOT_WAIT_PACING: SlotWaitPacing = SlotWaitPacing { poll: Duration::from_secs(crate::types::ROUND_SLOT_POLL_S) };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pause {
    Ticked,
    Cancelled,
}

#[derive(Debug)]
pub enum SlotWaitEnd {
    Cancelled,
    Gone(String),
    Failed(anyhow::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskGone(pub String);

impl std::fmt::Display for TaskGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "task {} is gone or closed", self.0)
    }
}

impl std::error::Error for TaskGone {}

pub(crate) async fn still_open(store: &Store, task: &str) -> anyhow::Result<()> {
    match store.blocking().task(task).await? {
        None => Err(TaskGone(task.to_owned()).into()),
        Some(t) if t.close_state.is_some() => Err(TaskGone(task.to_owned()).into()),
        Some(_) => Ok(()),
    }
}

#[allow(async_fn_in_trait)]
pub trait SlotWaitHost {
    async fn beat(&mut self);
    async fn ask(&mut self) -> anyhow::Result<RoundSlotOut>;
    async fn pause(&mut self, poll: Duration) -> Pause;
}

pub async fn wait_for_slot(host: &mut impl SlotWaitHost, pacing: SlotWaitPacing) -> Result<RoundSlotOut, SlotWaitEnd> {
    loop {
        host.beat().await;
        let slot = match host.ask().await {
            Ok(slot) => slot,
            Err(e) => {
                if let Some(gone) = e.downcast_ref::<TaskGone>() {
                    return Err(SlotWaitEnd::Gone(gone.0.clone()));
                }
                return Err(SlotWaitEnd::Failed(e));
            }
        };
        if slot.started {
            return Ok(slot);
        }
        if let Pause::Cancelled = host.pause(pacing.poll).await {
            return Err(SlotWaitEnd::Cancelled);
        }
    }
}

pub(super) struct ActivitySlotWait<'a> {
    ctx: &'a ActivityContext,
    store: &'a Store,
    sink: &'a ActivitySlotSink,
    task: &'a str,
    round: i64,
    last: String,
}

impl ActivitySlotWait<'_> {
    pub(super) fn new<'a>(ctx: &'a ActivityContext, store: &'a Store, sink: &'a ActivitySlotSink, task: &'a str, round: i64) -> ActivitySlotWait<'a> {
        ActivitySlotWait { ctx, store, sink, task, round, last: String::new() }
    }
}

impl SlotWaitHost for ActivitySlotWait<'_> {
    async fn beat(&mut self) {
        if let Err(e) = self.ctx.record_heartbeat(self.last.clone()).await {
            eprintln!("[round-slot-wait] task {}: the heartbeat could not be recorded: {e}", self.task);
        }
    }

    async fn ask(&mut self) -> anyhow::Result<RoundSlotOut> {
        still_open(self.store, self.task).await?;
        let store = self.store.clone();
        let configs: BTreeMap<String, crate::subscriptions::BotConfig> = store.blocking().run(|store| crate::subscriptions::configs_for(store)).await?;
        let slot = crate::subscriptions::check_round_slot(self.store, &configs, self.task, self.round, self.sink).await?;
        self.last = slot.reason.clone();
        Ok(slot)
    }

    async fn pause(&mut self, poll: Duration) -> Pause {
        tokio::select! {
            _ = self.ctx.cancelled() => Pause::Cancelled,
            _ = tokio::time::sleep(poll) => Pause::Ticked,
        }
    }
}
