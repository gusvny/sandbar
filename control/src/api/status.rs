use super::*;


pub(super) async fn status(State(s): State<Arc<ApiState>>) -> Response {
    let temporal_ok = tokio::time::timeout(Duration::from_secs(3), async {
        use futures::StreamExt;
        let mut st = s.temporal.list_workflows("ExecutionStatus = 'Running'", temporalio_client::WorkflowListOptions::default());
        let _ = st.next().await;
        Ok::<_, anyhow::Error>(())
    }).await.map(|r| r.is_ok()).unwrap_or(false);
    let gateway_ok = s.gateway_ok.load(std::sync::atomic::Ordering::Relaxed);
    (
        StatusCode::OK,
        Json(json!({
            "sandbar": s.version,
            "version": s.version,
            "build": s.build,
            "api": "v1",
            "temporal": { "reachable": temporal_ok, "address": std::env::var("TEMPORAL_ADDRESS").unwrap_or_else(|_| "http://127.0.0.1:7234".into()) },
            "gateway": { "reachable": gateway_ok, "admin": std::env::var("SANDBAR_GATEWAY_ADMIN").unwrap_or_else(|_| "http://127.0.0.1:8794".into()) },
            "pid": std::process::id(),
            "memory": crate::memory::status_json(crate::memory::resident(), s.store.db_connections(), &s.events, crate::memory::uptime().as_secs()),
        })),
    ).into_response()
}
