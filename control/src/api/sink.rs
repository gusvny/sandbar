use super::*;
use crate::store::SessionRow;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

pub struct SessionSink {
    pub state: Arc<ApiState>,
}

#[async_trait]
impl crate::subscriptions::RoundSink for SessionSink {
    async fn is_busy(&self, session_id: &str) -> bool {
        self.state.running.get(session_id).await.is_some()
    }
    async fn deliver(&self, session: &SessionRow, text: String) -> Result<(), String> {
        let mut rx = super::start_session_round(&self.state, session.clone(), text, None).await?;
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        Ok(())
    }
    async fn deliver_wake(&self, session: &SessionRow, text: String, source: Value) -> Result<(), String> {
        let mut rx = super::start_session_round(&self.state, session.clone(), text, Some(source)).await?;
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        Ok(())
    }
    async fn write_line(&self, session: &SessionRow, text: String) -> Result<(), String> {
        let info = crate::agent_runtime::SessionInfo::from(session);
        crate::sessions::append_notice(&self.state.store, &self.state.data_dir, &info, &text).await.map_err(|e| format!("{e:#}"))
    }
    async fn hand_over(&self, session: &SessionRow, message: &str) -> Result<String, String> {
        let (settled, outcome) = tokio::sync::oneshot::channel();
        let mut events =
            super::start_session_round_as(&self.state, session.clone(), message.to_owned(), None, crate::session_tools::RoundStarter::Itself, Some(settled)).await?;
        while events.recv().await.is_some() {}
        crate::sessions::retire_session_turns(&self.state.store, &self.state.gateway, &self.state.running, &self.state.data_dir, &session.id).await;
        outcome.await.map(|outcome| outcome.text).map_err(|_| format!("the hand-over turn of session {} did not run", session.id))
    }
    async fn open_with(&self, session: &SessionRow, opening: &str) -> Result<(), String> {
        let info = crate::agent_runtime::SessionInfo::from(session);
        sandbar_agent::transcript::append_opening(&self.state.store, &self.state.data_dir, &info, opening).await.map_err(|e| format!("{e:#}"))
    }
    async fn reopen(&self, store: &Store, session: &SessionRow, wake: String, source: Value, reason: crate::reopen::StaleReason, now: DateTime<Utc>) -> Result<(), String> {
        let (state, store, session) = (self.state.clone(), store.clone(), session.clone());
        tokio::spawn(async move {
            if let Err(e) = crate::reopen::run(&store, &SessionSink { state }, &session, Some((wake, source)), reason, now).await {
                eprintln!("[scheduler] bot session {} was not reopened: {e}", session.id);
            }
        });
        Ok(())
    }
}
