use super::*;

#[derive(Debug)]
pub(crate) struct Cancelled {
    pub(crate) during: String,
    pub(crate) reason: String,
}

#[allow(async_fn_in_trait)]
pub(crate) trait DecisionLatch {
    async fn wait_latched(&mut self, what: &str) -> Result<(), Cancelled>;
    fn latched(&self) -> Option<Decision>;
    fn unlatch(&mut self);
}

pub(crate) struct QuickdevLatch<'a> {
    pub(crate) ctx: &'a mut WorkflowContext<Quickdev>,
}

impl DecisionLatch for QuickdevLatch<'_> {
    async fn wait_latched(&mut self, what: &str) -> Result<(), Cancelled> {
        self.ctx.wait_condition(|s| s.decision.is_some()).await.map_err(|e| Cancelled { during: "approval".into(), reason: format!("cancelled while {what}: {e}") })
    }

    fn latched(&self) -> Option<Decision> {
        self.ctx.state(|s| s.decision.clone())
    }

    fn unlatch(&mut self) {
        self.ctx.state_mut(|s| s.decision = None);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wait {
    pub(crate) kind: WaitKind,
    pub(crate) older: bool,
}

impl From<WaitKind> for Wait {
    fn from(kind: WaitKind) -> Self {
        Self { kind, older: false }
    }
}

impl Wait {
    pub(crate) fn older(kind: WaitKind) -> Self {
        Self { kind, older: true }
    }

    pub(crate) fn accepts(self, decision: &str) -> bool {
        self.kind.accepts(decision) || (self.older && decision == "continue")
    }
}

#[derive(Debug, Clone)]
pub(crate) enum WaitEnd {
    Closed(RunResult),
    Taken(Decision),
}

pub(crate) async fn await_decision_on<L: DecisionLatch>(latch: &mut L, wait: Wait, what: &str) -> Result<Decision, Cancelled> {
    loop {
        latch.wait_latched(what).await?;
        let decision = latch.latched().unwrap_or_default();
        latch.unlatch();
        if wait.accepts(&decision.decision) {
            return Ok(decision);
        }
        eprintln!("[quickdev] task: a {:?} decision arrived at a {:?} wait and was dropped; the task keeps waiting", decision.decision, wait.kind);
    }
}
