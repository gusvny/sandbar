use super::*;
use axum::extract::RawQuery;

pub const REPORTS_UNREACHABLE: &str = "gateway reports unreachable";

pub(super) async fn gateway_health_report(State(s): State<Arc<ApiState>>, RawQuery(query): RawQuery) -> Response {
    forwarded(&s, "health", query.as_deref()).await
}

pub(super) async fn gateway_usage_report(State(s): State<Arc<ApiState>>, RawQuery(query): RawQuery) -> Response {
    forwarded(&s, "usage", query.as_deref()).await
}

pub(super) async fn gateway_latency_report(State(s): State<Arc<ApiState>>, RawQuery(query): RawQuery) -> Response {
    let query = match query {
        Some(q) if names_stall_s(&q) => Some(q),
        other => {
            let bound = stall_bound(&s).await;
            Some(match other.filter(|q| !q.is_empty()) {
                Some(q) => format!("{q}&stall_s={bound}"),
                None => format!("stall_s={bound}"),
            })
        }
    };
    forwarded(&s, "latency", query.as_deref()).await
}

async fn forwarded(s: &Arc<ApiState>, report: &str, query: Option<&str>) -> Response {
    let target = format!("/admin/reports/{report}{}", query.map(|q| format!("?{q}")).unwrap_or_default());
    match s.gateway.report(report, query).await {
        Ok(answer) => {
            let status = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::BAD_GATEWAY);
            let body = axum::body::Body::from(answer.body);
            match answer.content_type {
                Some(content_type) => (status, [(axum::http::header::CONTENT_TYPE, content_type)], body).into_response(),
                None => (status, body).into_response(),
            }
        }
        Err(unanswered) => {
            eprintln!("[reports] GET {target} on {}: {}", s.gateway.admin, unanswered.cause());
            (StatusCode::BAD_GATEWAY, Json(json!({ "error": REPORTS_UNREACHABLE }))).into_response()
        }
    }
}

pub(super) async fn answered_health_report(s: &Arc<ApiState>) -> Option<crate::gateway::HealthReport> {
    let asked = format!("GET /admin/reports/health on {}", s.gateway.admin);
    let answer = match s.gateway.report("health", None).await {
        Ok(answer) if answer.status == 200 => answer,
        Ok(answer) => {
            eprintln!("[models] {asked} answered {}; no model carries a health", answer.status);
            return None;
        }
        Err(unanswered) => {
            eprintln!("[models] {asked}: {}; no model carries a health", unanswered.cause());
            return None;
        }
    };
    match serde_json::from_slice::<crate::gateway::HealthReport>(&answer.body) {
        Ok(report) => Some(report),
        Err(e) => {
            eprintln!("[models] {asked} answered a body that is not a health report ({e}); no model carries a health");
            None
        }
    }
}

fn names_stall_s(query: &str) -> bool {
    query.split('&').filter(|piece| !piece.is_empty()).any(|piece| piece.split('=').next() == Some("stall_s"))
}

async fn stall_bound(s: &Arc<ApiState>) -> u64 {
    s.store.blocking().run(strictest_declared_agent_stall_s).await.ok().flatten().unwrap_or(sandbar_agent::types::DEFAULT_AGENT_STALL_S)
}

fn strictest_declared_agent_stall_s(store: &Store) -> Option<u64> {
    store
        .projects()
        .ok()?
        .into_iter()
        .filter_map(|row| project::load_workspace(Path::new(&row.workspace)).ok())
        .flat_map(|loaded| loaded.project.workflows.into_values())
        .filter(|workflow| !workflow.disabled)
        .filter_map(|workflow| workflow.agent_stall_s)
        .min()
}
