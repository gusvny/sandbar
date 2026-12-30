//! The bridge between the control plane's store and gateway and the `sandbar-agent` crate.
//!
//! The agent runtime (the developer and reviewer rounds, the session turn runner, the
//! sandbox, the transcript helpers) moved to `sandbar-agent`, which does not depend on the
//! control plane. It asks for what it needs through three small traits; this module is the
//! one place that implements them for the control plane's own values, so the dependency
//! points one way: control -> agent.
//!
//! Nothing here decides anything: each method either calls the store or gateway method of
//! the same name, or maps one value (`Gateway::issue`'s `Issued` onto the runtime's
//! `IssuedToken`, a `SessionRow` onto the runtime's `SessionInfo`).
#![allow(unreachable_pub)]
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use rpi_ai::types::ImageContent;
use serde_json::Value;
use temporalio_sdk::activities::ActivityContext;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::gateway::Gateway;
use crate::store::{SessionRow, Store};
use crate::types::{HEARTBEAT_INTERVAL_S, HeartbeatProgress};
use sandbar_agent::services::{Gateway as GatewayTrait, Heartbeat, IssuedToken, SessionStore, TokenStanding};
pub use sandbar_agent::services::SessionInfo;
use sandbar_agent::transcript::SessionMessageRow;

impl From<&SessionRow> for SessionInfo {
    fn from(s: &SessionRow) -> SessionInfo {
        SessionInfo {
            id: s.id.clone(),
            project: s.project.clone(),
            kind: s.kind.clone(),
            model: s.model.clone(),
            thinking: s.thinking.clone(),
            path: s.path.clone(),
            // The session's own history policy; a row that states none keeps the defaults
            // (a 150k window, refreshed once another 50k falls out).
            history: sandbar_agent::turn::session_history_policy(s.history_window, s.history_refresh),
            bot: (s.kind == "bot").then(|| s.bot_name.clone()).flatten(),
        }
    }
}

impl SessionStore for Store {
    fn session_info(&self, id: &str) -> anyhow::Result<Option<SessionInfo>> {
        let id = id.to_owned();
        let row = self.blocking().run_sync(move |store| store.session(&id));
        Ok(row?.as_ref().map(SessionInfo::from))
    }

    fn sessions_without_path(&self, kind: &str) -> anyhow::Result<Vec<SessionInfo>> {
        let kind = kind.to_owned();
        let rows = self.blocking().run_sync(move |store| store.sessions_without_path(&kind));
        Ok(rows?.iter().map(SessionInfo::from).collect())
    }

    fn project_workspace(&self, project: &str) -> Option<PathBuf> {
        let project = project.to_owned();
        self.blocking().run_sync(move |store| store.project(&project).ok().flatten().map(|p| PathBuf::from(p.workspace)))
    }

    fn session_messages(&self, id: &str) -> anyhow::Result<Vec<SessionMessageRow>> {
        let id = id.to_owned();
        self.blocking().run_sync(move |store| store.session_messages(&id))
    }

    fn set_session_path(&self, id: &str, path: &str) -> anyhow::Result<()> {
        let (id, path) = (id.to_owned(), path.to_owned());
        self.blocking().run_sync(move |store| store.set_session_path(&id, &path))
    }

    fn set_session_token(&self, id: &str, token: &str) -> anyhow::Result<()> {
        let (id, token) = (id.to_owned(), token.to_owned());
        self.blocking().run_sync(move |store| store.set_session_token(&id, &token))
    }

    fn set_session_model(&self, id: &str, model: &str) -> anyhow::Result<()> {
        let (id, model) = (id.to_owned(), model.to_owned());
        self.blocking().run_sync(move |store| store.set_session_model(&id, &model))
    }

    fn image_blocks(&self, data_dir: &Path, kind: &str, project: &str, session_id: &str, ids: &[String]) -> Vec<ImageContent> {
        let (data_dir, kind, project, session_id, ids) =
            (data_dir.to_path_buf(), kind.to_owned(), project.to_owned(), session_id.to_owned(), ids.to_vec());
        self.blocking().run_sync(move |store| crate::sessions::image_blocks(store, &data_dir, &kind, &project, &session_id, &ids))
    }

    fn upsert_task_round_transcript(&self, id: &str, task: &str, project: &str, role: &str, model: &str, kind: &str, path: &str, agent_session: &str) -> anyhow::Result<()> {
        let (id, task, project, role, model, kind, path, agent_session) = (
            id.to_owned(), task.to_owned(), project.to_owned(), role.to_owned(), model.to_owned(), kind.to_owned(), path.to_owned(), agent_session.to_owned(),
        );
        self.blocking().run_sync(move |store| store.upsert_task_round_transcript(&id, &task, &project, &role, &model, &kind, &path, &agent_session))
    }

    fn upsert_task_transcript(&self, task: &str, project: &str, role: &str, model: &str, path: &str, agent_session: &str) -> anyhow::Result<()> {
        let (task, project, role, model, path, agent_session) =
            (task.to_owned(), project.to_owned(), role.to_owned(), model.to_owned(), path.to_owned(), agent_session.to_owned());
        self.blocking().run_sync(move |store| store.upsert_task_transcript(&task, &project, &role, &model, &path, &agent_session))
    }

    fn task_record(&self, task: &str) -> anyhow::Result<Value> {
        let task = task.to_owned();
        self.blocking().run_sync(move |store| Ok(crate::workflow::handover_record(&store.activities_of(&task)?, &store.notes_of(&task)?)))
    }
}

#[async_trait]
impl GatewayTrait for Gateway {
    fn proxy(&self) -> &str {
        &self.proxy
    }

    async fn max_output_tokens(&self, model_id: &str, token: &str) -> u64 {
        Gateway::max_output_tokens(self, model_id, token).await
    }

    async fn model_settings(&self, model_id: &str, token: &str) -> sandbar_agent::services::ModelSettings {
        Gateway::model_settings(self, model_id, token).await
    }

    async fn issue(&self, task_id: &str, project: &str, ttl_s: u64, bot: Option<&str>) -> anyhow::Result<IssuedToken> {
        let issued = Gateway::issue_for(self, task_id, project, ttl_s, bot).await?;
        Ok(IssuedToken { id: issued.id, token: issued.token, expires_at: issued.expires_at })
    }

    async fn usage(&self, token_id: &str) -> anyhow::Result<Value> {
        Gateway::usage(self, token_id).await
    }

    async fn token_standing(&self, id: &str) -> anyhow::Result<TokenStanding> {
        Gateway::token_standing(self, id).await
    }
}

/// The round's side of the heartbeat: it only updates a watch channel. No network call, no
/// Temporal context and no lock is touched here, so a long synchronous section in the round
/// (the harness loop, a sandbox wait, a 400 KB transcript read) cannot starve the heartbeat.
pub struct RoundHeartbeat {
    progress: watch::Sender<HeartbeatProgress>,
    failure: watch::Receiver<Option<String>>,
}

impl RoundHeartbeat {
    pub fn new(progress: watch::Sender<HeartbeatProgress>, failure: watch::Receiver<Option<String>>) -> Self {
        Self { progress, failure }
    }
}

#[async_trait]
impl Heartbeat for RoundHeartbeat {
    async fn record_heartbeat(&self, state: &str, step: i64) -> anyhow::Result<()> {
        // A heartbeat task that stopped — because Temporal rejected the beat or the activity
        // was cancelled — leaves its reason here; the round then stops as it did when it sent
        // the heartbeat itself.
        if let Some(e) = self.failure.borrow().clone() {
            return Err(anyhow::anyhow!("{e}"));
        }
        // A send fails only when the heartbeat task has stopped (the activity ended); that
        // is not the round's failure.
        let _ = self.progress.send(HeartbeatProgress { state: state.to_owned(), step });
        Ok(())
    }
}

/// The heartbeat task's destination, as the agent runtime writes it. Temporal's
/// `ActivityContext` is a foreign type, so it is wrapped rather than implemented on directly.
/// Only the dedicated heartbeat task calls this; the round never does.
pub struct ActivityHeartbeat(pub ActivityContext);

#[async_trait]
impl Heartbeat for ActivityHeartbeat {
    async fn record_heartbeat(&self, state: &str, step: i64) -> anyhow::Result<()> {
        self.0
            .record_heartbeat(HeartbeatProgress { state: state.to_owned(), step })
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

/// A running heartbeat task. Dropping it (or calling [`HeartbeatTask::stop`]) ends the task;
/// the activity's own future owns it, so a round that ends, fails or is cancelled cannot
/// leave a heartbeat running.
pub struct HeartbeatTask {
    stop: CancellationToken,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl HeartbeatTask {
    pub async fn stop(mut self) {
        self.stop.cancel();
        if let Some(handle) = self.handle.take() {
            let _ = handle.await;
        }
    }
}

impl Drop for HeartbeatTask {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

/// Start the activity's heartbeat on a task of its own. The round only updates a watch
/// channel; this task calls Temporal every [`HEARTBEAT_INTERVAL_S`]. The activity options
/// allow [`crate::types::HEARTBEAT_TIMEOUT_S`] between beats; six missed beats is a dead
/// control plane, not a slow model call.
pub fn start_heartbeat(ctx: ActivityContext) -> (RoundHeartbeat, HeartbeatTask) {
    // The first beat carries the round's first step, not a zero the round never reaches: a
    // heartbeat lost before the first event still says `step 1; resuming`.
    let (progress_tx, progress_rx) = watch::channel(HeartbeatProgress { state: "running".into(), step: 1 });
    let (failure_tx, failure_rx) = watch::channel(None);
    let task = spawn_heartbeat_every(
        ActivityHeartbeat(ctx.clone()),
        progress_rx,
        failure_tx,
        Some(ctx),
        Duration::from_secs(HEARTBEAT_INTERVAL_S),
    );
    (RoundHeartbeat::new(progress_tx, failure_rx), task)
}

/// The same task with an interval a test can shorten and an optional activity context to
/// watch for cancellation. A rejected beat or a cancellation leaves its reason on `failure`,
/// where the round's next progress update sees it and stops.
pub(crate) fn spawn_heartbeat_every<H: Heartbeat + 'static>(
    destination: H,
    mut progress: watch::Receiver<HeartbeatProgress>,
    failure: watch::Sender<Option<String>>,
    cancel: Option<ActivityContext>,
    every: Duration,
) -> HeartbeatTask {
    let stop = CancellationToken::new();
    let token = stop.clone();
    let handle = tokio::spawn(async move {
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let cancelled = async {
            match &cancel {
                Some(ctx) => ctx.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::pin!(cancelled);
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                _ = &mut cancelled => {
                    let _ = failure.send(Some("activity cancelled or timed out".to_owned()));
                    break;
                }
                _ = tick.tick() => {
                    let p = progress.borrow_and_update().clone();
                    if let Err(e) = destination.record_heartbeat(&p.state, p.step).await {
                        // The activity was cancelled or its heartbeat rejected; tell the
                        // round through the watch channel and say why in the serve log.
                        eprintln!("[heartbeat] heartbeat failed at step {}: {e}", p.step);
                        let _ = failure.send(Some(format!("heartbeat rejected: {e}")));
                        break;
                    }
                }
            }
        }
    });
    HeartbeatTask { stop, handle: Some(handle) }
}

/// The runtime context of one round: the control plane's store, its gateway client and the
/// data directory the task transcripts live under.
pub fn ctx(c: &crate::activities::Ctx) -> sandbar_agent::Ctx<Store, Gateway> {
    sandbar_agent::Ctx::new(c.store.clone(), c.gateway.clone(), c.data_dir.clone())
}

#[cfg(test)]
mod heartbeat_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Recorded {
        beats: Arc<Mutex<Vec<(String, i64)>>>,
    }

    #[async_trait]
    impl Heartbeat for Recorded {
        async fn record_heartbeat(&self, state: &str, step: i64) -> anyhow::Result<()> {
            self.beats.lock().unwrap().push((state.to_owned(), step));
            Ok(())
        }
    }

    fn beats(r: &Recorded) -> Vec<(String, i64)> {
        r.beats.lock().unwrap().clone()
    }

    /// Wait until `at_least` beats have arrived, or fail with the beats that did. The
    /// heartbeat interval is the unit of time, so the deadline is generous: a loaded test
    /// host may schedule either task late, but it cannot hide a beat that was never sent.
    async fn wait_for_beats(fake: &Recorded, at_least: usize, within: Duration) -> Vec<(String, i64)> {
        tokio::time::timeout(within, async {
            loop {
                let seen = beats(fake);
                if seen.len() >= at_least {
                    return seen;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("expected at least {at_least} heartbeats, got {:?}", beats(fake)))
    }

    /// The spec's test: a round whose model call sleeps three times the heartbeat interval
    /// keeps its activity alive. The fake harness only sleeps; the beats come from the
    /// dedicated task, not from the round. The interval is the same injectable one the
    /// production factory passes (`HEARTBEAT_INTERVAL_S` there), shortened so the test is quick.
    #[tokio::test]
    async fn a_model_call_three_heartbeat_intervals_long_keeps_the_activity_alive() {
        let interval = Duration::from_millis(50);
        let (tx, rx) = watch::channel(HeartbeatProgress { state: "running".into(), step: 1 });
        let fake = Recorded::default();
        let (_failure_tx, failure_rx) = watch::channel(None);
        let round = RoundHeartbeat::new(tx, failure_rx);
        let task = spawn_heartbeat_every(fake.clone(), rx, _failure_tx, None, interval);
        // The dedicated task's first tick is immediate. Wait for it and for the round's
        // step update to be carried on a beat, so the model call starts just after a beat
        // and the count below covers whole intervals.
        wait_for_beats(&fake, 1, 20 * interval).await;
        round.record_heartbeat("running", 7).await.unwrap();
        let before = wait_for_beats(&fake, 2, 20 * interval).await.len();
        // The fake harness's model call: the round updates its step and then sleeps for
        // three heartbeat intervals. Nothing on this task sends a heartbeat.
        tokio::time::sleep(3 * interval).await;
        let beats = wait_for_beats(&fake, before + 2, 20 * interval).await;
        assert!(beats.len() > before + 1, "beats kept coming through the three-interval model call: {beats:?}");
        assert_eq!(beats.last(), Some(&("running".to_owned(), 7)), "the payload follows the round's progress: {beats:?}");
        task.stop().await;
    }

    /// A heartbeat the task could not send (the activity was cancelled or timed out) leaves
    /// its reason on the watch channel, so the round still stops as it did when it sent the
    /// heartbeat itself.
    #[tokio::test]
    async fn a_rejected_heartbeat_reaches_the_round_through_the_watch_channel() {
        let (progress_tx, _progress_rx) = watch::channel(HeartbeatProgress::default());
        let (failure_tx, failure_rx) = watch::channel(None);
        let round = RoundHeartbeat::new(progress_tx, failure_rx);
        assert!(round.record_heartbeat("running", 1).await.is_ok());
        failure_tx.send(Some("heartbeat rejected: timeout".to_owned())).unwrap();
        let err = round.record_heartbeat("running", 2).await.unwrap_err().to_string();
        assert!(err.contains("heartbeat rejected"), "{err}");
    }

    /// A long synchronous section on the round's own task (a transcript read, a sandbox wait)
    /// cannot starve the heartbeat: the beats are sent by another task on another worker.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_blocking_round_task_cannot_starve_the_heartbeat() {
        let (tx, rx) = watch::channel(HeartbeatProgress { state: "running".into(), step: 2 });
        let fake = Recorded::default();
        let (failure_tx, failure_rx) = watch::channel(None);
        let _round = RoundHeartbeat::new(tx.clone(), failure_rx);
        let task = spawn_heartbeat_every(fake.clone(), rx, failure_tx, None, Duration::from_millis(20));
        std::thread::sleep(Duration::from_millis(75));
        tx.send(HeartbeatProgress { state: "running".into(), step: 3 }).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let beats = beats(&fake);
        assert!(beats.len() >= 3, "beats went on while the round's thread was blocked: {beats:?}");
        task.stop().await;
    }
}
