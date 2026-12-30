use super::*;

pub(super) async fn get_settings(State(s): State<Arc<ApiState>>) -> Response {
    let settings = match s.store.blocking().run(crate::settings::Settings::load).await {
        Ok(settings) => settings,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    Json(settings.view()).into_response()
}

pub(super) async fn patch_settings(State(s): State<Arc<ApiState>>, headers: HeaderMap, Json(patch): Json<Value>) -> Response {
    let actor = actor_from_headers(&headers);
    if actor != "host" {
        return err(StatusCode::FORBIDDEN, "settings-need-a-person", format!("the settings are a person's to change, and {actor} is not a person: send no X-Sandbar-Actor header, or --as host"));
    }
    let current = match s.store.blocking().run(crate::settings::Settings::load).await {
        Ok(current) => current,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let next = match current.patched(&patch) {
        Ok(next) => next,
        Err(message) => return err(StatusCode::BAD_REQUEST, "settings-refused", message),
    };
    let kept = match s.store.blocking().run(move |store| next.keep(store).map(|_| next)).await {
        Ok(Ok(next)) => next,
        Ok(Err(e)) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    Json(kept.view()).into_response()
}
