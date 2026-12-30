//! How a chat turn stands and moves: idle, streaming, stopping. While a turn runs the
//! composer stays usable: a message sent then joins the client's steering queue (in
//! `ChatState`, one posted at a time) instead of opening a turn. Stop ends the turn by
//! itself. The server contract: `messages` while busy answers 202 `steered`, and the stream
//! carries `steered` when the agent picks the message up.

/// The states of a session's turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// Nothing runs.
    #[default]
    Idle,
    /// A turn's events are arriving; a message sent now joins the steering queue.
    Streaming,
    /// A stop was asked; waiting for the stream to end.
    Stopping,
}

/// What the person or the stream did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEvent {
    /// A message opens a turn of its own (only from Idle; the queue is `ChatState`'s).
    Send(String),
    /// Stop pressed or Escape in the chat.
    StopAsked,
    /// The stop endpoint answered; `false` when it refused or failed.
    StopAnswered(bool),
    /// Our own stream began.
    TurnStarted,
    /// The stream ended (done, error or broken).
    StreamEnded,
    /// The running loop took a steered message.
    Steered,
}

/// What the reducer does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Send the message as a new turn on the same session (nothing runs).
    Send(String),
    /// Ask the server to stop the session's turn.
    Stop,
}

/// A session's turn, as stored in the chat state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Turn {
    pub phase: Phase,
    /// Whether the stop endpoint answered since the stop was asked.
    pub stop_answered: bool,
    /// Whether the stream ended since the stop was asked (the two may come in either order).
    pub stream_ended: bool,
    /// Whether the running stream is ours (we opened it); a turn found running when the
    /// session was opened has no stream to wait for.
    pub attached: bool,
}

impl Turn {
    pub fn is_running(&self) -> bool {
        matches!(self.phase, Phase::Streaming | Phase::Stopping)
    }

    /// A stop is asked: neither answer nor stream end has come yet.
    fn ask_stop(&mut self) {
        self.stop_answered = false;
        self.stream_ended = !self.attached;
    }

    /// The stop is complete once the endpoint answered and the stream of ours ended,
    /// whichever came last; a turn found running when the session was opened has no stream
    /// to wait for.
    fn proceed(&mut self) -> Vec<Next> {
        if self.phase == Phase::Stopping && self.stop_answered && self.stream_ended {
            self.phase = Phase::Idle;
        }
        Vec::new()
    }

    /// Move the turn by one event and say what the reducer does next.
    pub fn on(&mut self, event: TurnEvent) -> Vec<Next> {
        match (&self.phase, event) {
            (Phase::Idle, TurnEvent::Send(text)) => {
                self.phase = Phase::Streaming;
                vec![Next::Send(text)]
            }
            // A message while the turn runs joins the client's queue (`ChatState`), not
            // this state machine: the turn goes on untouched.
            (Phase::Streaming, TurnEvent::StopAsked) => {
                self.ask_stop();
                self.phase = Phase::Stopping;
                vec![Next::Stop]
            }
            (Phase::Stopping, TurnEvent::StopAsked) => Vec::new(),
            (Phase::Stopping, TurnEvent::StopAnswered(_)) => {
                self.stop_answered = true;
                self.proceed()
            }
            (Phase::Stopping, TurnEvent::StreamEnded) => {
                self.stream_ended = true;
                self.proceed()
            }
            (_, TurnEvent::TurnStarted) => {
                self.phase = Phase::Streaming;
                self.attached = true;
                Vec::new()
            }
            (Phase::Streaming, TurnEvent::StreamEnded) => {
                self.phase = Phase::Idle;
                Vec::new()
            }
            // The other states have nothing to end or answer; a message in a running or
            // stopping turn is the queue's business, not this machine's.
            (_, TurnEvent::Send(_) | TurnEvent::Steered | TurnEvent::StopAsked | TurnEvent::StopAnswered(_) | TurnEvent::StreamEnded) => Vec::new(),
        }
    }
}

/// Whether the list ends with an agent reply whose turn was stopped: the status line then
/// says so in plain words, for a stop just now as for one read back from the history.
pub fn last_turn_was_stopped(items: &[crate::state::ChatItem]) -> bool {
    matches!(items.last(), Some(crate::state::ChatItem::Assistant { status, .. }) if status.as_deref() == Some("stopped"))
}

/// Forget a turn (another session was opened, the session ended).
pub fn reset(turn: &mut Turn) {
    *turn = Turn::default();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::reduce;

    fn turn() -> Turn {
        Turn::default()
    }

    #[test]
    fn a_message_starts_a_turn_and_its_end_rests() {
        let mut t = turn();
        assert_eq!(t.on(TurnEvent::Send("hi".into())), vec![Next::Send("hi".into())]);
        assert_eq!(t.phase, Phase::Streaming);
        assert!(t.is_running());
        assert_eq!(t.on(TurnEvent::TurnStarted), vec![]);
        assert_eq!(t.on(TurnEvent::StreamEnded), vec![]);
        assert_eq!(t.phase, Phase::Idle);
        assert!(!t.is_running());
    }

    #[test]
    fn a_message_while_streaming_is_the_queue_s_business_not_the_turn_s() {
        let mut t = turn();
        t.on(TurnEvent::Send("first".into()));
        t.on(TurnEvent::TurnStarted);
        assert_eq!(t.on(TurnEvent::Send("and also this".into())), vec![], "the queue takes it; the turn does not end");
        assert_eq!(t.phase, Phase::Streaming, "the turn does not end");
        assert_eq!(t.on(TurnEvent::Steered), vec![]);
        assert_eq!(t.phase, Phase::Streaming, "the turn still runs");
        assert_eq!(t.on(TurnEvent::StreamEnded), vec![]);
        assert_eq!(t.phase, Phase::Idle);
    }

    #[test]
    fn stop_still_stops_and_a_message_sent_while_stopping_changes_nothing_here() {
        let mut t = turn();
        t.on(TurnEvent::Send("hi".into()));
        t.on(TurnEvent::TurnStarted);
        assert_eq!(t.on(TurnEvent::StopAsked), vec![Next::Stop]);
        assert_eq!(t.phase, Phase::Stopping);
        assert_eq!(t.on(TurnEvent::StopAsked), vec![], "a second Stop while stopping asks nothing");
        assert_eq!(t.on(TurnEvent::Send("after the stop".into())), vec![], "the queue holds it");
        assert_eq!(t.on(TurnEvent::StreamEnded), vec![], "the stream ended first: the stop's answer is still awaited");
        assert_eq!(t.on(TurnEvent::StopAnswered(true)), vec![]);
        assert_eq!(t.phase, Phase::Idle);
    }

    #[test]
    fn a_stream_that_ends_without_a_stop_rests_and_a_failed_stop_changes_nothing() {
        let mut t = turn();
        t.on(TurnEvent::Send("first".into()));
        t.on(TurnEvent::TurnStarted);
        t.on(TurnEvent::Send("second".into()));
        assert_eq!(t.on(TurnEvent::StreamEnded), vec![]);
        assert_eq!(t.on(TurnEvent::StopAnswered(false)), vec![]);
        assert_eq!(t.phase, Phase::Idle, "no stop was asked; the stream simply ended");
    }

    #[test]
    fn a_turn_found_running_has_no_stream_to_wait_for() {
        let mut t = turn();
        t.phase = Phase::Streaming;
        t.attached = false;
        assert_eq!(t.on(TurnEvent::StopAsked), vec![Next::Stop]);
        assert_eq!(t.on(TurnEvent::StreamEnded), vec![], "no stream of ours: its end is not the signal");
        assert_eq!(t.on(TurnEvent::StopAnswered(true)), vec![]);
        assert_eq!(t.phase, Phase::Idle);
    }

    #[test]
    fn a_stop_overtaken_by_a_message_leaves_no_turn_behind() {
        let mut t = turn();
        t.on(TurnEvent::Send("first".into()));
        t.on(TurnEvent::TurnStarted);
        assert_eq!(t.on(TurnEvent::Send("go left".into())), vec![], "the queue holds it");
        assert_eq!(t.on(TurnEvent::StopAsked), vec![Next::Stop]);
        assert_eq!(t.on(TurnEvent::StreamEnded), vec![], "the stop's answer is still awaited");
        assert_eq!(t.on(TurnEvent::StopAnswered(true)), vec![]);
        assert_eq!(t.phase, Phase::Idle);
        // The next message opens a turn of its own as usual.
        assert_eq!(t.on(TurnEvent::Send("next".into())), vec![Next::Send("next".into())]);
        assert_eq!(t.phase, Phase::Streaming);
    }

    #[test]
    fn a_stopped_turn_is_known_from_its_status_word() {
        use crate::model::StreamEvent;
        let mut s = crate::state::AppState::default();
        s.chat_mut("p").session_id = Some("s".into());
        s.chat_mut("p").draft = "hi".into();
        reduce(&mut s, crate::state::Msg::SendDraft("p".into()));
        reduce(&mut s, crate::state::Msg::TurnStarted("p".into()));
        for ev in [StreamEvent::Text("part".into()), StreamEvent::Done(serde_json::json!({"status": "stopped"}))] {
            reduce(&mut s, crate::state::Msg::ChatEvent("p".into(), ev));
        }
        assert!(last_turn_was_stopped(&s.chat("p").items));
        reduce(&mut s, crate::state::Msg::ChatEvent("p".into(), StreamEvent::Done(serde_json::json!({"status": "done"}))));
        assert!(!last_turn_was_stopped(&s.chat("p").items));
    }

    #[test]
    fn events_that_mean_nothing_in_a_state_do_nothing() {
        let mut t = turn();
        assert_eq!(t.on(TurnEvent::StopAsked), vec![]);
        assert_eq!(t.on(TurnEvent::StopAnswered(true)), vec![]);
        assert_eq!(t.on(TurnEvent::StreamEnded), vec![]);
        assert_eq!(t.on(TurnEvent::Steered), vec![]);
        assert_eq!(t.phase, Phase::Idle);
        reset(&mut t);
        assert_eq!(t, Turn::default());
    }
}
