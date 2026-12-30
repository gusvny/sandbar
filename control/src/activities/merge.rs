    use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LandingWait {
    pub tickets: Vec<String>,
    pub branch: String,
}

pub(crate) fn landing_wait(store: &Store, t: &crate::store::TaskRow) -> Option<LandingWait> {
    if t.close_state.is_some() || t.workflow == crate::types::MERGE_WORKFLOW_NAME {
        return None;
    }
    let mut wait: Option<LandingWait> = None;
    for (repo, branch) in landing_branches(t) {
        for ticket in crate::api::merge_tickets_on(store, &t.project, &repo, &branch) {
            if crate::api::fix_tasks_of(store, &ticket.id).contains(&t.id) {
                continue;
            }
            let found = wait.get_or_insert_with(|| LandingWait { tickets: Vec::new(), branch: branch.clone() });
            if !found.tickets.contains(&ticket.id) {
                found.tickets.push(ticket.id);
            }
        }
    }
    wait
}

pub(crate) fn landing_wait_reason(wait: &LandingWait) -> String {
    let what = match wait.tickets.as_slice() {
        [one] => format!("merge ticket {one}"),
        many => format!("merge tickets {}", many.join(", ")),
    };
    format!("{what} for {} is open: a landing on the branch now would move the candidate it verifies, so this task lands once the ticket is approved or closed", wait.branch)
}

pub(crate) fn merge_ticket_wait_of(store: &Store, task: &str) -> Option<crate::types::MergeTicketWaitOut> {
    let t = store.task(task).ok().flatten()?;
    landing_wait(store, &t).map(|wait| crate::types::MergeTicketWaitOut { reason: landing_wait_reason(&wait), tickets: wait.tickets, branch: wait.branch })
}

pub(crate) fn auto_approve_of(store: &Store, ticket: &str) -> crate::types::MergeAutoApproveOut {
    let on = crate::settings::Settings::load(store).auto_approve_merges;
    let fix_in_flight = if on { crate::api::fix_tasks_of(store, ticket).into_iter().filter(|fix| fix_in_flight(store, fix)).collect() } else { Vec::new() };
    crate::types::MergeAutoApproveOut { on, fix_in_flight }
}

fn fix_in_flight(store: &Store, fix: &str) -> bool {
    let settled = store.task(fix).ok().flatten().zip(store.activities_of(fix).ok()).is_some_and(|(t, acts)| matches!(crate::workflow::fix_task_standpoint(&t, &acts).state.as_str(), "landed" | "canceled" | "handed_back"));
    !settled
}

    pub(crate) fn check_all(store: &Store, task: &str, repos: &[crate::types::MergeRepo]) -> Result<Vec<(String, String, String, String, String)>, LandProblem> {
        let mut checked = Vec::new();
        for r in repos {
            let wt = Path::new(&r.worktree);
            super::check::declaration_check(store, task, wt, &r.target, &r.commit).map_err(|e| LandProblem::Refused(e.to_string()))?;
            let (target_tip, source_tip) = check(wt, &r.target, &r.source, &r.commit)?;
            checked.push((r.id.clone(), r.target.clone(), r.source.clone(), target_tip, source_tip));
        }
        Ok(checked)
    }

    pub(crate) fn check(worktree: &Path, target: &str, source: &str, expected_source: &str) -> Result<(String, String), LandProblem> {
        let source_tip = rebase::branch_tip(worktree, source).map_err(|e| LandProblem::Refused(e.to_string()))?;
        if source_tip != expected_source {
            return Err(LandProblem::Refused(format!("{source} moved from {expected_source} to {source_tip} after the verifications; open a new merge ticket")));
        }
        let target_tip = rebase::branch_tip(worktree, target).map_err(|e| LandProblem::Refused(e.to_string()))?;
        if !rebase::is_descendant(worktree, &target_tip, &source_tip).map_err(|e| LandProblem::Refused(e.to_string()))? {
            return Err(LandProblem::Refused(format!("{source} is not a fast-forward of {target} (tip {target_tip}); nothing moved")));
        }
        Ok((target_tip, source_tip))
    }

    pub(crate) fn fast_forward(worktree: &Path, target: &str, source_tip: &str, target_tip: &str, task: &str) -> Result<(), LandProblem> {
        unverified::compare_and_swap(worktree, target, source_tip, target_tip, task)
    }

    pub(crate) fn update_main_checkout(worktree: &Path, target: &str, old: &str, new: &str) -> super::CheckoutRefresh {
        let repo = RepoTarget { id: String::new(), branch: target.to_owned(), mode: "fast-forward".into(), base_commit: old.to_owned(), worktree: worktree.to_string_lossy().into_owned() };
        super::refresh_main_checkout_from(&repo, new, target, Some(old))
    }

    #[cfg(test)]
    mod tests;
