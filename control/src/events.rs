//! The append-only in-memory event log behind `GET /v1/events?since=<id>`.
//! Fed by workflow and activity completion; each event carries a task id, a kind and the change.
#![allow(unreachable_pub)]
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::Notify;

pub const MAX_EVENTS: usize = 5_000;
pub const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub id: u64,
    pub at: String,
    pub task: String,
    pub kind: String,
    pub change: Value,
}

impl Event {
    fn weight(&self) -> usize {
        self.task.len() + self.kind.len() + self.at.len() + 64 + self.change.to_string().len()
    }
}

#[derive(Default)]
struct Inner {
    events: VecDeque<Event>,
    bytes: usize,
    last_id: u64,
}

#[derive(Clone, Default)]
pub struct EventLog {
    inner: Arc<Mutex<Inner>>,
    notify: Arc<Notify>,
}

impl EventLog {
    pub fn new() -> EventLog {
        EventLog::default()
    }

    pub fn push(&self, task: &str, kind: &str, change: Value) -> u64 {
        let id = {
            let mut v = self.inner.lock().unwrap();
            v.last_id += 1;
            let id = v.last_id;
            let event = Event { id, at: crate::store::now(), task: task.to_owned(), kind: kind.to_owned(), change };
            v.bytes += event.weight();
            v.events.push_back(event);
            while v.events.len() > 1 && (v.events.len() > MAX_EVENTS || v.bytes > MAX_BYTES) {
                if let Some(dropped) = v.events.pop_front() {
                    v.bytes = v.bytes.saturating_sub(dropped.weight());
                }
            }
            id
        };
        self.notify.notify_waiters();
        id
    }

    /// Events with id greater than `since` (ordered). An empty vec means "nothing new".
    pub fn after(&self, since: u64) -> Vec<Event> {
        let v = self.inner.lock().unwrap();
        v.events.iter().filter(|e| e.id > since).cloned().collect()
    }

    pub fn first_id(&self) -> u64 {
        let v = self.inner.lock().unwrap();
        v.events.front().map(|e| e.id).unwrap_or(v.last_id + 1)
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().events.len()
    }

    pub fn bytes(&self) -> usize {
        self.inner.lock().unwrap().bytes
    }

    /// Wait until an event with id > `since` exists or `timeout` passes. Returns the events.
    pub async fn wait_after(&self, since: u64, timeout: std::time::Duration) -> Vec<Event> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let ev = self.after(since);
            if !ev.is_empty() {
                return ev;
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return Vec::new();
            }
            let n = self.notify.clone();
            let _ = tokio::time::timeout(left, n.notified()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_increase_and_filter_by_since() {
        let l = EventLog::new();
        assert_eq!(l.push("t", "task", serde_json::json!({"state":"running"})), 1);
        assert_eq!(l.push("t", "activity", serde_json::json!({"kind":"agent"})), 2);
        assert_eq!(l.after(0).len(), 2);
        assert_eq!(l.after(1).len(), 1);
        assert_eq!(l.after(2).len(), 0);
        assert_eq!(l.after(1)[0].kind, "activity");
        assert_eq!((l.len(), l.first_id(), l.bytes() > 0), (2, 1, true));
        assert_eq!(EventLog::new().first_id(), 1, "an empty log holds nothing before id 1");
    }

    #[test]
    fn the_log_keeps_the_newest_events_and_drops_the_oldest_past_the_cap() {
        let l = EventLog::new();
        for i in 1..=(MAX_EVENTS as u64 + 100) {
            l.push("t", "task", serde_json::json!({"i": i}));
        }
        assert_eq!(l.len(), MAX_EVENTS, "the cap holds");
        assert_eq!(l.first_id(), 101, "the first hundred events were dropped");
        assert_eq!(l.after(0)[0].id, 101, "a reader from the start gets what is kept, not a gap");
        assert_eq!(l.after(100).len(), MAX_EVENTS, "a reader at the oldest held id gets all of it");
        assert_eq!(l.after(100 + MAX_EVENTS as u64).len(), 0);
        assert_eq!(l.push("t", "task", serde_json::json!({})), MAX_EVENTS as u64 + 101, "ids keep counting past the drops");
        assert_eq!(l.first_id(), 102);
        assert!(l.bytes() <= MAX_BYTES);
    }

    #[test]
    fn the_log_is_bounded_by_bytes_too_whatever_the_event_count() {
        let l = EventLog::new();
        let big = "x".repeat(1024 * 1024);
        for i in 1..=64 {
            l.push("t", "approval-required", serde_json::json!({"view": big, "i": i}));
        }
        assert!(l.len() < 64, "a log of megabyte events does not hold all of them: {}", l.len());
        assert!(l.bytes() <= MAX_BYTES, "the byte cap holds: {}", l.bytes());
        assert!(l.len() >= MAX_BYTES / (1024 * 1024) - 1, "as many whole events as the cap allows are kept: {}", l.len());
        assert_eq!(l.after(0).last().unwrap().change["i"], 64, "the newest is kept");
        assert_eq!(l.first_id(), 65 - l.len() as u64, "the oldest held id names what was dropped");
    }

    #[tokio::test]
    async fn a_waiter_is_woken_by_a_push_even_when_the_log_drops_events() {
        let l = EventLog::new();
        let w = l.clone();
        let waiter = tokio::spawn(async move { w.wait_after(0, std::time::Duration::from_secs(5)).await });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        for _ in 0..(MAX_EVENTS + 10) {
            l.push("t", "task", serde_json::json!({}));
        }
        let got = waiter.await.unwrap();
        assert_eq!(got.len(), MAX_EVENTS, "the waiter gets what the log kept after its cursor");
        assert_eq!(got[0].id, 11);
    }
}
