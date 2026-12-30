#![allow(unreachable_pub)]

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::Duration;

use crate::services::{Gateway, IssuedToken, TokenStanding};

pub const RENEW_WITHIN_S: i64 = 60;
const RENEW_ATTEMPTS: u32 = 3;
const RENEW_RETRY_AFTER: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renewal {
    pub task_id: String,
    pub project: String,
    pub ttl_s: u64,
    pub bot: Option<String>,
}

#[derive(Debug)]
pub enum RenewalRefused {
    Revoked,
    Gateway(anyhow::Error),
}

impl std::fmt::Display for RenewalRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenewalRefused::Revoked => write!(f, "the gateway no longer lists this token, so it was revoked"),
            RenewalRefused::Gateway(e) => write!(f, "the gateway did not issue a new token: {e:#}"),
        }
    }
}

type RenewedListener = Box<dyn Fn(Vec<IssuedToken>) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

pub struct RoundToken {
    current: RwLock<IssuedToken>,
    history: StdMutex<Vec<IssuedToken>>,
    renewal: Option<(Renewal, Arc<dyn Gateway + Send + Sync>)>,
    renewing: tokio::sync::Mutex<()>,
    refused: AtomicBool,
    listeners: StdMutex<Vec<RenewedListener>>,
}

impl std::fmt::Debug for RoundToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoundToken")
            .field("id", &self.current.read().unwrap().id)
            .field("expires_at", &self.current.read().unwrap().expires_at)
            .field("ids", &self.ids())
            .field("renewing", &self.renewal.is_some())
            .finish()
    }
}

impl RoundToken {
    pub fn fixed(token: impl Into<String>) -> RoundToken {
        let first = IssuedToken { id: String::new(), token: token.into(), expires_at: 0 };
        RoundToken {
            current: RwLock::new(first.clone()),
            history: StdMutex::new(vec![first]),
            renewal: None,
            renewing: tokio::sync::Mutex::new(()),
            refused: AtomicBool::new(false),
            listeners: StdMutex::new(Vec::new()),
        }
    }

    pub fn renewing(first: IssuedToken, renewal: Renewal, gateway: Arc<dyn Gateway + Send + Sync>) -> RoundToken {
        RoundToken {
            current: RwLock::new(first.clone()),
            history: StdMutex::new(vec![first]),
            renewal: Some((renewal, gateway)),
            renewing: tokio::sync::Mutex::new(()),
            refused: AtomicBool::new(false),
            listeners: StdMutex::new(Vec::new()),
        }
    }

    pub fn id(&self) -> String {
        self.current.read().unwrap().id.clone()
    }

    pub fn expires_at(&self) -> i64 {
        self.current.read().unwrap().expires_at
    }

    pub fn ids(&self) -> Vec<String> {
        self.history.lock().unwrap().iter().map(|t| t.id.clone()).collect()
    }

    pub fn bearer(&self) -> String {
        self.current.read().unwrap().token.clone()
    }

    pub fn is_renewing(&self) -> bool {
        self.renewal.is_some()
    }

    pub fn due_at(&self, now: i64) -> bool {
        let current = self.current.read().unwrap();
        let Some((renewal, _)) = &self.renewal else { return false };
        current.expires_at > 0 && now >= current.expires_at - renewal_margin(renewal.ttl_s)
    }

    pub fn on_renewed(&self, listener: impl Fn(Vec<IssuedToken>) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + 'static) {
        self.listeners.lock().unwrap().push(Box::new(listener));
    }

    pub async fn renew_if_due(&self) -> Result<IssuedToken, RenewalRefused> {
        let current = self.current.read().unwrap().clone();
        let Some((renewal, gateway)) = self.renewal.as_ref() else { return Ok(current) };
        if self.refused.load(Ordering::SeqCst) {
            return Err(RenewalRefused::Revoked);
        }
        if !self.due_at(now_s()) {
            return Ok(current);
        }
        let _one_at_a_time = self.renewing.lock().await;
        if self.refused.load(Ordering::SeqCst) {
            return Err(RenewalRefused::Revoked);
        }
        let current = self.current.read().unwrap().clone();
        if !self.due_at(now_s()) {
            return Ok(current);
        }
        let mut last = None;
        for attempt in 1..=RENEW_ATTEMPTS {
            match gateway.token_standing(&current.id).await {
                Ok(TokenStanding::Revoked) => {
                    self.refused.store(true, Ordering::SeqCst);
                    eprintln!(
                        "[agent] task {}: gateway token {} is no longer listed by the gateway, so it was revoked: it is not renewed, and the round ends with the gateway's refusal",
                        renewal.task_id, current.id
                    );
                    return Err(RenewalRefused::Revoked);
                }
                Ok(_) => {}
                Err(e) => {
                    eprintln!("[agent] task {}: gateway token {} could not be looked up (attempt {attempt}/{RENEW_ATTEMPTS}): {e:#}", renewal.task_id, current.id);
                    last = Some(e);
                    tokio::time::sleep(RENEW_RETRY_AFTER).await;
                    continue;
                }
            }
            match gateway.issue(&renewal.task_id, &renewal.project, renewal.ttl_s, renewal.bot.as_deref()).await {
                Ok(next) => {
                    eprintln!(
                        "[agent] task {}: gateway token {} reached its renewal point (expires at {}); renewed as {} (expires at {}), issued for the same task",
                        renewal.task_id, current.id, current.expires_at, next.id, next.expires_at
                    );
                    self.swap(next.clone()).await;
                    return Ok(next);
                }
                Err(e) => {
                    eprintln!("[agent] task {}: gateway token {} could not be renewed (attempt {attempt}/{RENEW_ATTEMPTS}): {e:#}", renewal.task_id, current.id);
                    last = Some(e);
                    tokio::time::sleep(RENEW_RETRY_AFTER).await;
                }
            }
        }
        Err(RenewalRefused::Gateway(last.unwrap()))
    }

    async fn swap(&self, next: IssuedToken) {
        *self.current.write().unwrap() = next.clone();
        let history = {
            let mut history = self.history.lock().unwrap();
            history.push(next);
            history.clone()
        };
        let mut listeners = std::mem::take(&mut *self.listeners.lock().unwrap());
        for listener in &mut listeners {
            listener(history.clone()).await;
        }
        self.listeners.lock().unwrap().extend(listeners);
    }
}

fn renewal_margin(ttl_s: u64) -> i64 {
    RENEW_WITHIN_S.min((ttl_s / 4) as i64)
}

fn now_s() -> i64 {
    chrono::Utc::now().timestamp()
}

#[derive(Debug, Clone)]
pub enum Bearer {
    Fixed(String),
    Round(Arc<RoundToken>),
}

impl Bearer {
    pub async fn presented(&self) -> String {
        match self {
            Bearer::Fixed(token) => token.clone(),
            Bearer::Round(token) => match token.renew_if_due().await {
                Ok(next) => next.token,
                Err(refused) => {
                    eprintln!("[agent] gateway token {} was not renewed ({}): the request presents the current token", token.id(), refused);
                    token.bearer()
                }
            },
        }
    }

    pub fn current(&self) -> String {
        match self {
            Bearer::Fixed(token) => token.clone(),
            Bearer::Round(token) => token.bearer(),
        }
    }
}

impl From<&str> for Bearer {
    fn from(token: &str) -> Self {
        Bearer::Fixed(token.to_owned())
    }
}

impl From<&String> for Bearer {
    fn from(token: &String) -> Self {
        Bearer::Fixed(token.clone())
    }
}

impl From<String> for Bearer {
    fn from(token: String) -> Self {
        Bearer::Fixed(token)
    }
}

impl From<Arc<RoundToken>> for Bearer {
    fn from(token: Arc<RoundToken>) -> Self {
        Bearer::Round(token)
    }
}

impl From<&Arc<RoundToken>> for Bearer {
    fn from(token: &Arc<RoundToken>) -> Self {
        Bearer::Round(token.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::ModelSettings;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct FakeGateway {
        standing: StdMutex<VecDeque<Result<TokenStanding, String>>>,
        issues: StdMutex<Vec<(String, String, u64, Option<String>)>>,
        issue_answers: StdMutex<VecDeque<Result<IssuedToken, String>>>,
        lookups: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl Gateway for FakeGateway {
        fn proxy(&self) -> &str {
            ""
        }
        async fn max_output_tokens(&self, _model_id: &str, _token: &str) -> u64 {
            0
        }
        async fn model_settings(&self, _model_id: &str, _token: &str) -> ModelSettings {
            ModelSettings::default()
        }
        async fn issue(&self, task_id: &str, project: &str, ttl_s: u64, bot: Option<&str>) -> anyhow::Result<IssuedToken> {
            self.issues.lock().unwrap().push((task_id.to_owned(), project.to_owned(), ttl_s, bot.map(str::to_owned)));
            self.issue_answers.lock().unwrap().pop_front().unwrap_or(Err("no answer scripted".to_owned())).map_err(anyhow::Error::msg)
        }
        async fn usage(&self, _token_id: &str) -> anyhow::Result<serde_json::Value> {
            Ok(serde_json::json!({}))
        }
        async fn token_standing(&self, id: &str) -> anyhow::Result<TokenStanding> {
            self.lookups.fetch_add(1, Ordering::SeqCst);
            assert_eq!(id, "tok-1", "the standing asked about is the round's current token");
            self.standing.lock().unwrap().pop_front().unwrap_or(Ok(TokenStanding::Live)).map_err(anyhow::Error::msg)
        }
    }

    fn first(expires_at: i64) -> IssuedToken {
        IssuedToken { id: "tok-1".to_owned(), token: "sbt-1".to_owned(), expires_at }
    }

    fn renewal() -> Renewal {
        Renewal { task_id: "261222-t0k3".to_owned(), project: "demo".to_owned(), ttl_s: 7_200, bot: Some("Cod".to_owned()) }
    }

    fn gateway() -> Arc<FakeGateway> {
        Arc::new(FakeGateway::default())
    }

    fn second() -> Result<IssuedToken, String> {
        Ok(IssuedToken { id: "tok-2".to_owned(), token: "sbt-2".to_owned(), expires_at: 4_000_000_000 })
    }

    #[test]
    fn a_fixed_token_is_never_due() {
        let token = RoundToken::fixed("test-token");
        assert!(!token.is_renewing());
        assert!(!token.due_at(i64::MAX / 2), "a token the round cannot renew is never due, whatever the clock says");
        assert_eq!(token.ids(), [""]);
    }

    #[tokio::test]
    async fn a_token_within_its_margin_is_renewed_for_the_same_task_and_everyone_who_holds_it_sees_the_new_one() {
        let gateway = gateway();
        gateway.issue_answers.lock().unwrap().push_back(second());
        let token = Arc::new(RoundToken::renewing(first(now_s() + 30), renewal(), gateway.clone()));
        let seen = Arc::new(StdMutex::new(Vec::<Vec<String>>::new()));
        token.on_renewed({
            let seen = seen.clone();
            move |tokens| {
                let seen = seen.clone();
                Box::pin(async move { seen.lock().unwrap().push(tokens.iter().map(|t| t.id.clone()).collect()); })
            }
        });
        assert!(token.due_at(now_s()), "thirty seconds left is inside the minute a request renews within");
        assert!(!token.due_at(now_s() - 60), "a token with more than the margin left is not due");
        let bearer = Bearer::Round(token.clone());
        assert_eq!(bearer.current(), "sbt-1");
        assert_eq!(bearer.presented().await, "sbt-2");
        assert_eq!(token.id(), "tok-2");
        assert_eq!(token.bearer(), "sbt-2");
        assert_eq!(token.ids(), ["tok-1", "tok-2"], "the first token stays on the record");
        assert_eq!(*gateway.issues.lock().unwrap(), [("261222-t0k3".to_owned(), "demo".to_owned(), 7_200, Some("Cod".to_owned()))], "the new token is bound to the same task, project, lifetime and bot");
        assert_eq!(*seen.lock().unwrap(), [vec!["tok-1".to_owned(), "tok-2".to_owned()]], "whoever records the round's tokens is told once, with the whole record");
    }

    #[tokio::test]
    async fn a_token_past_its_expiry_that_the_gateway_still_lists_is_renewed() {
        let gateway = gateway();
        gateway.standing.lock().unwrap().push_back(Ok(TokenStanding::Expired));
        gateway.issue_answers.lock().unwrap().push_back(second());
        let token = RoundToken::renewing(first(now_s() - 3_600), renewal(), gateway.clone());
        assert_eq!(token.renew_if_due().await.unwrap().id, "tok-2", "a renewal that comes late is still a renewal");
        assert_eq!(gateway.lookups.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_token_the_gateway_no_longer_lists_is_not_renewed() {
        let gateway = gateway();
        gateway.standing.lock().unwrap().push_back(Ok(TokenStanding::Revoked));
        gateway.issue_answers.lock().unwrap().push_back(second());
        let token = Arc::new(RoundToken::renewing(first(now_s() - 1), renewal(), gateway.clone()));
        let refused = token.renew_if_due().await.expect_err("a revoked token is not renewed");
        assert!(matches!(refused, RenewalRefused::Revoked), "{refused}");
        assert!(gateway.issues.lock().unwrap().is_empty(), "nothing is asked of the gateway's issue route");
        assert_eq!(token.ids(), ["tok-1"], "the record is unchanged");
        gateway.standing.lock().unwrap().push_back(Ok(TokenStanding::Live));
        assert_eq!(Bearer::Round(token.clone()).presented().await, "sbt-1", "the request goes out with the revoked token, and the gateway's 401 ends the round");
        assert_eq!(gateway.lookups.load(Ordering::SeqCst), 1, "once the gateway said the token was revoked, the round does not ask again");
        assert!(gateway.issues.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_token_that_is_not_due_is_left_alone() {
        let gateway = gateway();
        gateway.issue_answers.lock().unwrap().push_back(second());
        let token = RoundToken::renewing(first(now_s() + 7_000), renewal(), gateway.clone());
        assert_eq!(token.renew_if_due().await.unwrap().id, "tok-1");
        assert_eq!(gateway.lookups.load(Ordering::SeqCst), 0, "the gateway is not asked about a token that is not due");
        assert!(gateway.issues.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_refused_issue_is_tried_again_and_then_the_current_token_is_presented() {
        let answering = gateway();
        answering.issue_answers.lock().unwrap().push_back(Err("admin unreachable".to_owned()));
        answering.issue_answers.lock().unwrap().push_back(Err("admin unreachable".to_owned()));
        answering.issue_answers.lock().unwrap().push_back(second());
        let token = Arc::new(RoundToken::renewing(first(now_s() - 1), renewal(), answering.clone()));
        assert_eq!(Bearer::Round(token.clone()).presented().await, "sbt-2", "the third attempt issued the token");
        assert_eq!(token.ids(), ["tok-1", "tok-2"]);

        let refusing = gateway();
        for _ in 0..RENEW_ATTEMPTS {
            refusing.issue_answers.lock().unwrap().push_back(Err("admin unreachable".to_owned()));
        }
        let token = Arc::new(RoundToken::renewing(first(now_s() - 1), renewal(), refusing.clone()));
        let refused = token.renew_if_due().await.expect_err("an issue the gateway keeps refusing is reported");
        assert!(refused.to_string().contains("admin unreachable"), "{refused}");
        assert_eq!(refusing.issues.lock().unwrap().len(), RENEW_ATTEMPTS as usize);
        assert_eq!(Bearer::Round(token.clone()).presented().await, "sbt-1", "the request falls back to the current token");
        assert_eq!(token.ids(), ["tok-1"]);
    }

    #[test]
    fn the_margin_never_reaches_past_a_quarter_of_a_lifetime() {
        assert_eq!(renewal_margin(7_200), 60);
        assert_eq!(renewal_margin(240), 60);
        assert_eq!(renewal_margin(4), 1);
        assert_eq!(renewal_margin(3), 0);
    }
}
