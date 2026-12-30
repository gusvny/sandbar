use super::*;

#[async_trait]
pub(crate) trait TaskFronting: Send + Sync {
    async fn front(&self, id: &str, actor: &str) -> Result<Value, ApiFault>;
}

pub(crate) struct ControlFronting(pub(crate) Arc<ApiState>);

#[async_trait]
impl TaskFronting for ControlFronting {
    async fn front(&self, id: &str, actor: &str) -> Result<Value, ApiFault> {
        crate::api::front_as(&self.0, id, actor).await
    }
}

pub(crate) async fn run(ctx: &BotActionToolContext, task: &str, bot: &str) -> Result<Value, ApiFault> {
    let view = ctx.fronting.front(task, bot).await?;
    let passed = view["front"]["passed"].as_array().map(|p| p.len()).unwrap_or(0);
    let happened = match passed {
        0 => format!("moved {task} to the front of its queue: it is first in line"),
        1 => format!("moved {task} to the front of its queue, past 1 task"),
        n => format!("moved {task} to the front of its queue, past {n} tasks"),
    };
    let mut v = json!({"action": "front", "bot": bot, "task": task, "fronted_by": bot, "by": bot, "view": view});
    recorded(&mut v, ctx.record_own(bot, &happened).await);
    Ok(v)
}
