use super::*;


pub(super) async fn gateway_catalog(s: &Arc<ApiState>) -> Result<Vec<crate::gateway::ModelInfo>, Response> {
    s.gateway.catalog().await.map_err(|e| {
        err(StatusCode::BAD_GATEWAY, "gateway-unreachable", format!("cannot ask the gateway for its models: {e:#}"))
    })
}

pub(super) fn model_ids(catalog: &[crate::gateway::ModelInfo]) -> Vec<String> {
    catalog.iter().map(|m| m.id.clone()).collect()
}

pub(super) fn models_available(catalog: &[crate::gateway::ModelInfo]) -> Value {
    serde_json::to_value(catalog).unwrap_or_else(|_| json!([]))
}

#[derive(serde::Serialize)]
struct ServedModel<'a> {
    #[serde(flatten)]
    model: &'a crate::gateway::ModelInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    health: Option<crate::gateway::ModelHealth>,
}

#[derive(serde::Serialize)]
struct ServedModels<'a> {
    models: Vec<ServedModel<'a>>,
}

pub(super) async fn list_gateway_models(State(s): State<Arc<ApiState>>) -> Response {
    let catalog = match gateway_catalog(&s).await {
        Ok(models) => models,
        Err(r) => return r,
    };
    let health = super::reports::answered_health_report(&s).await;
    let models = catalog.iter().map(|model| ServedModel { model, health: health.as_ref().and_then(|report| crate::gateway::model_health(&model.id, report)) }).collect();
    Json(ServedModels { models }).into_response()
}
