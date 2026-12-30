#![allow(unreachable_pub)]
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Instant;

use rpi_agent::events::AgentEmitter;
use rpi_agent::tool_program_observation::ToolProgramObserver;
use rpi_agent::AgentEvent;
use rpi_harness::agent_harness::{AgentHarness, WeakAgentHarness};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::transcript::WAIT_ENTRY_TYPE;

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

const ANSWERED_TO_MAX_CHARS: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitKind {
    Retry,
    TransportFallback,
    ThrottleWait,
}

impl WaitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::TransportFallback => "transport_fallback",
            Self::ThrottleWait => "throttle_wait",
        }
    }

    pub fn of(error: &str) -> Self {
        let lower = error.to_ascii_lowercase();
        if http_status(error) == Some(429) || crate::types::provider_quota(error) || THROTTLE_WORDS.iter().any(|w| lower.contains(w)) {
            return Self::ThrottleWait;
        }
        if FALLBACK_WORDS.iter().any(|w| lower.contains(w)) {
            return Self::TransportFallback;
        }
        Self::Retry
    }

}

const THROTTLE_WORDS: &[&str] = &["rate limit", "rate_limit", "rate-limit", "ratelimit", "usage limit", "usage_limit", "too many requests", "quota", "throttl", "resourceexhausted", "resource exhausted"];
const FALLBACK_WORDS: &[&str] = &["fallback", "falling back", "fell back", "fall back"];

fn http_status(text: &str) -> Option<u16> {
    let at = text.find("http error ")? + "http error ".len();
    let digits: String = text[at..].chars().take_while(char::is_ascii_digit).collect();
    (digits.len() == 3).then(|| digits.parse().ok()).flatten()
}

const CLASSES: &[(&str, &str)] = &[
    ("io_kind=connectionreset", "connection reset"),
    ("io_kind=connectionrefused", "connection refused"),
    ("io_kind=connectionaborted", "connection aborted"),
    ("io_kind=brokenpipe", "broken pipe"),
    ("io_kind=timedout", "timed out"),
    ("io_kind=unexpectedeof", "unexpected eof"),
    ("interrupted sse body", "interrupted sse body"),
    ("error reading sse body", "sse body read error"),
    ("connection reset", "connection reset"),
    ("reset by peer", "connection reset"),
    ("connection closed", "connection closed"),
    ("unexpected eof", "unexpected eof"),
    ("timed out", "timed out"),
    ("timeout", "timed out"),
];

pub fn answered_to(error: &str) -> String {
    if let Some(status) = http_status(error) {
        return format!("http {status}");
    }
    let lower = error.to_ascii_lowercase();
    if let Some((_, name)) = CLASSES.iter().find(|(mark, _)| lower.contains(mark)) {
        return (*name).to_owned();
    }
    let first = error.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let cut: String = first.chars().take(ANSWERED_TO_MAX_CHARS).collect();
    if cut.chars().count() < first.chars().count() { format!("{cut}…") } else { cut }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Wait {
    pub kind: WaitKind,
    pub attempt: u32,
    pub waited_s: f64,
    pub answered_to: String,
}

impl Wait {
    pub fn data(&self) -> Value {
        json!({
            "kind": self.kind,
            "attempt": self.attempt,
            "waited_s": round_ms(self.waited_s),
            "answered_to": self.answered_to,
        })
    }
}

fn round_ms(s: f64) -> f64 {
    (s * 1000.0).round() / 1000.0
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WaitFigures {
    pub total_s: f64,
    pub retries: usize,
    pub transport_fallbacks: usize,
    pub throttle_waits: usize,
}

impl WaitFigures {
    pub fn add(&mut self, wait: &Wait) {
        self.total_s += wait.waited_s;
        match wait.kind {
            WaitKind::Retry => self.retries += 1,
            WaitKind::TransportFallback => self.transport_fallbacks += 1,
            WaitKind::ThrottleWait => self.throttle_waits += 1,
        }
    }

    pub fn waited(&self) -> bool {
        self.retries + self.transport_fallbacks + self.throttle_waits > 0
    }

    pub fn fields(&self) -> Option<Value> {
        if !self.waited() {
            return None;
        }
        let mut counts = serde_json::Map::new();
        for (kind, n) in [(WaitKind::Retry, self.retries), (WaitKind::TransportFallback, self.transport_fallbacks), (WaitKind::ThrottleWait, self.throttle_waits)] {
            if n > 0 {
                counts.insert(kind.as_str().to_owned(), json!(n));
            }
        }
        Some(json!({ "wait_s": round_ms(self.total_s), "waits": counts }))
    }
}

struct Pending {
    kind: WaitKind,
    attempt: u32,
    answered_to: String,
    started: Instant,
}

struct Shared {
    harness: StdMutex<Option<WeakAgentHarness>>,
    pending: StdMutex<Option<Pending>>,
    figures: StdMutex<WaitFigures>,
}

pub struct Waits {
    inner: Arc<dyn AgentEmitter>,
    shared: Arc<Shared>,
}

impl Waits {
    pub fn new(inner: Arc<dyn AgentEmitter>) -> Self {
        Self {
            inner,
            shared: Arc::new(Shared { harness: StdMutex::new(None), pending: StdMutex::new(None), figures: StdMutex::new(WaitFigures::default()) }),
        }
    }

    pub fn set_harness(&self, harness: &AgentHarness) {
        *self.shared.harness.lock().unwrap() = Some(harness.downgrade());
    }

    pub fn figures(&self) -> WaitFigures {
        self.shared.figures.lock().unwrap().clone()
    }

    pub async fn flush(&self) {
        Shared::close_pending(&self.shared).await;
    }
}

impl Shared {
    async fn pass(self: Arc<Self>, inner: Arc<dyn AgentEmitter>, event: AgentEvent, injected: bool) {
        match &event {
            AgentEvent::RetryScheduled { attempt, error, .. } => {
                self.close_pending().await;
                *self.pending.lock().unwrap() = Some(Pending { kind: WaitKind::of(error), attempt: *attempt, answered_to: answered_to(error), started: Instant::now() });
            }
            AgentEvent::AgentStart => self.close_pending().await,
            _ => {}
        }
        if injected {
            inner.emit_injected(event).await;
        } else {
            inner.emit(event).await;
        }
    }

    async fn close_pending(&self) {
        let pending = self.pending.lock().unwrap().take();
        let Some(p) = pending else { return };
        let wait = Wait { kind: p.kind, attempt: p.attempt, waited_s: p.started.elapsed().as_secs_f64(), answered_to: p.answered_to };
        self.figures.lock().unwrap().add(&wait);
        let harness = self.harness.lock().unwrap().as_ref().and_then(WeakAgentHarness::upgrade);
        let Some(harness) = harness else {
            eprintln!("[agent] a {} wait of {:.3} s before attempt {} could not be recorded: no live harness", wait.kind.as_str(), wait.waited_s, wait.attempt);
            return;
        };
        if let Err(e) = harness.append_custom_entry(WAIT_ENTRY_TYPE, Some(wait.data())).await {
            eprintln!("[agent] cannot record the {} wait before attempt {} in the transcript: {e}", wait.kind.as_str(), wait.attempt);
        }
    }
}

impl AgentEmitter for Waits {
    fn tool_program_observer(&self) -> Option<Arc<dyn ToolProgramObserver>> {
        self.inner.tool_program_observer()
    }

    fn emit(&self, event: AgentEvent) -> BoxFuture<'static, ()> {
        let shared = Arc::clone(&self.shared);
        let inner = Arc::clone(&self.inner);
        Box::pin(async move { shared.pass(inner, event, false).await })
    }

    fn emit_injected(&self, event: AgentEvent) -> BoxFuture<'static, ()> {
        let shared = Arc::clone(&self.shared);
        let inner = Arc::clone(&self.inner);
        Box::pin(async move { shared.pass(inner, event, true).await })
    }

    fn try_emit(&self, event: AgentEvent) {
        self.inner.try_emit(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpi_agent::events::BroadcastEmitter;
    use rpi_harness::types::AgentHarnessOptions;

    #[test]
    fn a_retry_is_classified_from_what_its_error_says() {
        for error in [
            "http error 429: {\"error\":{\"code\":\"1308\",\"message\":\"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18\"}}",
            "http error 429: retry after a pause",
            "HTTP 429 Too Many Requests",
            "review: http error 429: Rate limit exceeded",
            "provider error [rate_limit_exceeded]: please slow down",
            "provider error [1308]: Usage limit reached for 5 hour",
            "http error 429: {\"error\":{\"message\":\"Insufficient quota\"}}",
        ] {
            assert_eq!(WaitKind::of(error), WaitKind::ThrottleWait, "{error}");
        }
        for error in [
            "sse error: interrupted sse body: error decoding response body (caused by: error reading a body from connection; end of file before message length reached)",
            "http error: http transport error (connect=false, timed_out=true, request=true, body=false): operation timed out",
            "http error 502: Bad Gateway",
            "http error 503: Service Unavailable",
            "http error 503: exceeded request buffer limit while retrying upstream",
            "the run used 1429 tokens over its limit reached",
        ] {
            assert_eq!(WaitKind::of(error), WaitKind::Retry, "{error}");
        }
        assert_eq!(WaitKind::of("websocket closed; falling back to the sse transport"), WaitKind::TransportFallback);
        assert_eq!(WaitKind::of("http error 429: falling back to another endpoint"), WaitKind::ThrottleWait, "the provider's limit is read first");
        for kind in [WaitKind::Retry, WaitKind::TransportFallback, WaitKind::ThrottleWait] {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(kind.as_str()), "the entry's kind is the word the spec names");
            assert_eq!(serde_json::from_value::<WaitKind>(json!(kind.as_str())).unwrap(), kind);
        }
    }

    #[test]
    fn the_wait_answers_to_a_status_or_an_error_class() {
        assert_eq!(answered_to("http error 429: {\"error\":{\"message\":\"Usage limit reached\"}}"), "http 429");
        assert_eq!(answered_to("http error 503: Service Unavailable"), "http 503");
        assert_eq!(answered_to("sse error: interrupted sse body: error decoding response body (caused by: end of file before message length reached)"), "interrupted sse body");
        assert_eq!(answered_to("http error: http transport error (connect=false, timed_out=true, request=true, body=false): operation timed out"), "timed out");
        assert_eq!(answered_to("http error: http transport error (connect=true, timed_out=false, request=true, body=false): error sending request; io_kind=ConnectionReset, os_error=Some(54)"), "connection reset");
        assert_eq!(answered_to("provider error [overloaded]: the model is overloaded\nmore lines follow"), "provider error [overloaded]: the model is overloaded");
        let long = "x".repeat(200);
        let cut = answered_to(&long);
        assert_eq!(cut.chars().count(), ANSWERED_TO_MAX_CHARS + 1);
        assert!(cut.ends_with('…'));
        assert_eq!(answered_to(""), "");
    }

    #[test]
    fn the_figures_name_only_what_was_waited() {
        assert_eq!(WaitFigures::default().fields(), None, "a clean turn names nothing");
        let mut figures = WaitFigures::default();
        figures.add(&Wait { kind: WaitKind::ThrottleWait, attempt: 1, waited_s: 2.0004, answered_to: "http 429".into() });
        figures.add(&Wait { kind: WaitKind::ThrottleWait, attempt: 2, waited_s: 4.0, answered_to: "http 429".into() });
        figures.add(&Wait { kind: WaitKind::Retry, attempt: 3, waited_s: 1.5, answered_to: "interrupted sse body".into() });
        assert!(figures.waited());
        assert_eq!((figures.retries, figures.transport_fallbacks, figures.throttle_waits), (1, 0, 2));
        assert_eq!(figures.fields(), Some(json!({"wait_s": 7.5, "waits": {"retry": 1, "throttle_wait": 2}})));
        let entry = Wait { kind: WaitKind::ThrottleWait, attempt: 2, waited_s: 2.0004, answered_to: "http 429".into() };
        assert_eq!(entry.data(), json!({"kind": "throttle_wait", "attempt": 2, "waited_s": 2.0, "answered_to": "http 429"}));
        let read: Wait = serde_json::from_value(entry.data()).unwrap();
        assert_eq!((read.kind, read.attempt, read.waited_s, read.answered_to.as_str()), (WaitKind::ThrottleWait, 2, 2.0, "http 429"));
    }

    #[tokio::test]
    async fn a_harness_that_keeps_this_emitter_is_released_with_its_last_owner() {
        let (emitter, _rx) = BroadcastEmitter::new(16);
        let waits = Arc::new(Waits::new(Arc::new(emitter)));
        let harness = AgentHarness::create(AgentHarnessOptions { agent_emitter: Some(waits.clone()), ..Default::default() }).await.unwrap();
        let weak = harness.downgrade();
        waits.set_harness(&harness);
        drop(harness);
        drop(waits);
        assert!(weak.upgrade().is_none(), "the harness outlived its last owner: the emitter it keeps holds it");
    }
}
