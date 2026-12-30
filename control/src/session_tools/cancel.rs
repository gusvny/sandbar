use super::*;

#[async_trait]
pub(crate) trait TaskCancelling: Send + Sync {
    async fn cancel(&self, id: &str, actor: &str, through: &str) -> Result<Value, ApiFault>;
}

pub(crate) struct ControlCancelling(pub(crate) Arc<ApiState>);

#[async_trait]
impl TaskCancelling for ControlCancelling {
    async fn cancel(&self, id: &str, actor: &str, through: &str) -> Result<Value, ApiFault> {
        crate::api::cancel_as(&self.0, id, actor, through).await
    }
}

pub(crate) const THROUGH: &str = "bot_action cancel";

pub(crate) async fn run(ctx: &BotActionToolContext, task: &str, bot: &str) -> Result<Value, ApiFault> {
    let view = ctx.cancelling.cancel(task, bot, THROUGH).await?;
    let closed = view.get("close_state").and_then(Value::as_str).unwrap_or("?");
    let history = if view.get("history_error").is_some_and(|e| !e.is_null()) { "its history not written" } else { "its history written" };
    let happened = format!("cancelled {task}: closed {closed}, {history}");
    let mut v = json!({"action": "cancel", "bot": bot, "task": task, "cancelled_by": bot, "by": bot, "view": view});
    recorded(&mut v, ctx.record_own(bot, &happened).await);
    Ok(v)
}
