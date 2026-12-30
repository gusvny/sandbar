use super::*;



#[derive(Deserialize)]
pub(super) struct EventsQuery {
    #[serde(default)]
    since: u64,
}

pub(super) async fn events(State(s): State<Arc<ApiState>>, Query(q): Query<EventsQuery>) -> Response {
    let ev = s.events.wait_after(q.since, std::time::Duration::from_secs(25)).await;
    let next = ev.last().map(|e| e.id).unwrap_or(q.since);
    let first = s.events.first_id();
    Json(json!({ "events": ev, "next": next, "first": first })).into_response()
}
