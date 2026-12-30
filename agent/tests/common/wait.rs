pub const WAIT_BUDGET: std::time::Duration = std::time::Duration::from_secs(120);
const POLL: std::time::Duration = std::time::Duration::from_millis(20);

pub async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + WAIT_BUDGET;
    while !ready() {
        assert!(std::time::Instant::now() < deadline, "{what}: not within {WAIT_BUDGET:?}");
        tokio::time::sleep(POLL).await;
    }
}

pub async fn within_budget<T, F: std::future::IntoFuture<Output = T>>(what: &str, future: F) -> T {
    match tokio::time::timeout(WAIT_BUDGET, future).await {
        Ok(out) => out,
        Err(_) => panic!("{what}: not within {WAIT_BUDGET:?}"),
    }
}
