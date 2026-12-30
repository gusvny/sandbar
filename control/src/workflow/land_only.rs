use super::*;

#[workflow]
#[derive(Default, Clone)]
pub struct LandOnly {
    pub state: &'static str,
    pub detail: String,
}

#[workflow_methods]
impl LandOnly {
    #[query]
    pub fn state(&self, _ctx: &WorkflowContextView) -> Value {
        json!({ "state": self.state, "detail": self.detail, "reds": [], "waiting_approval": false })
    }

    pub(crate) fn set(ctx: &mut WorkflowContext<Self>, state: &'static str, detail: &str) {
        ctx.state_mut(|s| {
            s.state = state;
            s.detail = detail.to_owned();
        });
    }

    fn close_input(input: &TaskInput, close_state: &str, reason: Option<String>, landed: Vec<(String, String)>) -> CloseIn {
        CloseIn {
            task: input.task.clone(),
            project: input.project.clone(),
            workspace: input.workspace.clone(),
            title: input.title.clone(),
            desc: input.desc.clone(),
            spec_files: input.spec_files.clone(),
            close_state: close_state.into(),
            reason,
            landed,
            history: input.history.clone(),
            token_ids: Vec::new(),
            rounds: 1,
            no_checks: true,
            actor: None,
            review_note: None,
        }
    }

    #[run]
    pub async fn run(ctx: &mut WorkflowContext<Self>, input: TaskInput) -> WorkflowResult<RunResult> {
        Self::set(ctx, "pending", "workflow started (land-only: no agent, no verification, no approval)");
        let mut landed: Vec<(String, String)> = Vec::new();
        let mut skipped: Vec<(String, String)> = Vec::new();
        for repo in &input.repos {
            Self::set(ctx, "running", &format!("land-only: repository {}", repo.id));
            let step = ctx.execute_activity(
                Acts::land_only,
                LandOnlyIn { task: input.task.clone(), project: input.project.clone(), repo: repo.clone(), title: input.title.clone(), desc: input.desc.clone(), run_dir: input.run_dir.clone() },
                land_only_options(),
            ).await;
            match step {
                Ok(o) => match (o.outcome.as_str(), o.commit) {
                    ("landed", Some(sha)) => landed.push((repo.id.clone(), sha)),
                    (_, _) => skipped.push((repo.id.clone(), o.reason.unwrap_or_else(|| o.outcome.clone()))),
                },
                Err(ActivityExecutionError::Cancelled(e)) => {
                    Self::set(ctx, "closed", "closing after cancellation");
                    let _ = ctx.execute_activity(Acts::close, Self::close_input(&input, "canceled", Some(format!("land-only was cancelled: {e}")), landed.clone()), close_options()).await;
                    return Ok(RunResult { close_state: "canceled".into(), reason: Some(format!("land-only was cancelled: {e}")), landed: Vec::new(), history_error: None });
                }
                Err(e) => skipped.push((repo.id.clone(), format!("the step failed: {}", activity_message(&e)))),
            }
        }
        let (close_state, reason) = crate::activities::land_only::close_decision(
            &landed.iter().map(|(r, _)| r.clone()).collect::<Vec<_>>(),
            &skipped,
        );
        Self::set(ctx, "closed", "closing");
        let close = ctx.execute_activity(Acts::close, Self::close_input(&input, &close_state, reason.clone(), landed.clone()), quick_options()).await;
        match close {
            Ok(c) => run_end(RunResult { close_state: c.close_state, reason: c.reason, landed, history_error: c.history_error }),
            Err(e) => Ok(RunResult {
                close_state: "canceled".into(),
                reason: Some(format!("landed but close did not run: {}; the task stays open until reconciliation", activity_message(&e))),
                landed,
                history_error: None,
            }),
        }
    }
}
