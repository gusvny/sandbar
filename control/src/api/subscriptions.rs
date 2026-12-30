use super::*;



#[derive(Deserialize)]
pub(super) struct PostSubscription {
    source: Value,
    condition: Value,
    prompt: String,
    #[serde(default)]
    created_by: Option<String>,
    #[serde(default)]
    expires_at: Option<String>,
    #[serde(default)]
    once: bool,
}

pub(super) async fn list_subscriptions(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    if let Err(e) = load_session(&s, &id).await {
        return e;
    }
    match s.store.blocking().subscriptions_of(&id).await {
        Ok(rows) => Json(json!(rows.iter().map(crate::subscriptions::view).collect::<Vec<_>>())).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    }
}

pub(super) async fn post_subscription(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Json(b): Json<PostSubscription>) -> Response {
    let session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let req = crate::subscriptions::CreateRequest {
        source: b.source,
        condition: b.condition,
        prompt: b.prompt,
        created_by: b.created_by.unwrap_or_else(|| "host".into()),
        expires_at: b.expires_at,
        once: b.once,
    };
    let (store, session) = (s.store.clone(), session.clone());
    let now = chrono::Utc::now();
    let made = store.blocking().run(move |store| {
        let cfg = crate::subscriptions::config_for(store, &session.project);
        crate::subscriptions::create(store, &session, &cfg, now, req)
    }).await;
    match made {
        Ok(Ok(row)) => (StatusCode::OK, Json(crate::subscriptions::view(&row))).into_response(),
        Ok(Err(m)) => err(StatusCode::BAD_REQUEST, "subscription-refused", m),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    }
}

pub(super) async fn delete_subscription(State(s): State<Arc<ApiState>>, AxumPath((id, sub)): AxumPath<(String, String)>) -> Response {
    let session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let row = match s.store.blocking().subscription(&sub).await {
        Ok(Some(r)) => r,
        Ok(None) => return err(StatusCode::NOT_FOUND, "subscription-not-found", format!("subscription {sub:?} does not exist")),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    if row.session_id != session.id {
        return err(StatusCode::FORBIDDEN, "subscription-owned-by-another-session", format!("subscription {sub:?} belongs to session {}; {id} may not remove it", row.session_id));
    }
    match s.store.blocking().delete_subscription(&sub).await {
        Ok(_) => (StatusCode::OK, Json(json!({"id": sub, "removed": true}))).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    }
}
