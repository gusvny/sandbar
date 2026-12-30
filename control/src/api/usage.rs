use super::*;

pub const USAGE_UNREACHABLE: &str = "gateway usage unreachable";

pub(super) async fn task_usage(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    if s.store.blocking().task(&id).await.ok().flatten().is_none() {
        return err(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist"));
    }
    let activity = match s.store.blocking().activities_of(&id).await {
        Ok(activity) => activity,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let rows = match s.gateway.usage_rows(&id).await {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("[usage] GET /admin/usage/rows?task={id} on {}: {e:#}", s.gateway.admin);
            return err(StatusCode::BAD_GATEWAY, USAGE_UNREACHABLE, format!("{e:#}"));
        }
    };
    let report = crate::usage::report(&id, &activity, &rows, chrono::Utc::now().timestamp());
    crate::usage::announce(&id, &report.buckets, report.cap);
    Json(&report).into_response()
}
