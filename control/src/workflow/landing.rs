use super::*;

pub(crate) fn red_after_rebase_lands(bot_branch_landing: bool, targets: &BTreeMap<String, String>) -> bool {
    bot_branch_landing && lands_on_bot_branches(targets)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RedLandingNext {
    RetryLanding,
    OneMoreRound,
}

pub(crate) fn red_landing_wait(rule_recorded: bool) -> Wait {
    if rule_recorded {
        Wait::from(WaitKind::Rework)
    } else {
        Wait::older(WaitKind::Approval)
    }
}

pub(crate) fn landing_retry_wait() -> Wait {
    Wait::older(WaitKind::Approval)
}

pub(crate) type Earned = (String, String);

pub(crate) struct Rebased {
    pub repo: String,
    pub approved: String,
    pub tree: Option<String>,
    pub checks_stand: bool,
}

pub(crate) fn stood_after_rebase(rule: bool, targets: &BTreeMap<String, String>, rebased: &[Rebased]) -> Option<BTreeMap<String, Earned>> {
    if rebased.is_empty() || !rule || !lands_on_bot_branches(targets) || rebased.iter().any(|r| !r.checks_stand || r.tree.is_none()) {
        return None;
    }
    Some(rebased.iter().map(|r| (r.repo.clone(), (r.approved.clone(), r.tree.clone().unwrap_or_default()))).collect())
}

pub(crate) fn checks_earned_on<'a>(stood: &'a BTreeMap<String, Earned>, repo_id: &str, commit: &str) -> Option<&'a Earned> {
    stood.get(repo_id).filter(|(earned, _)| earned != commit)
}

pub(crate) fn keep_earned(stood: &mut BTreeMap<String, Earned>, now: BTreeMap<String, Earned>) {
    for (repo, earned) in now {
        stood.entry(repo).or_insert(earned);
    }
}

pub(crate) fn earned_evidence(earned: &str, tree: &str) -> String {
    format!("; earned on {earned} before the landing's rebase and not run again on the rebased tree {tree}, because the tip had moved")
}

pub(crate) fn red_landing_next(decision: &Decision, rounds_rework: bool) -> RedLandingNext {
    match (decision.decision.as_str(), rounds_rework) {
        ("continue", true) => RedLandingNext::OneMoreRound,
        _ => RedLandingNext::RetryLanding,
    }
}

pub(crate) fn approval_verifications(input: &TaskInput, changed: &BTreeMap<String, String>, green: &BTreeMap<String, Value>) -> Vec<(String, String, String)> {
    let fallback = match input.repos.first() {
        Some(r) => r.clone(),
        None => return Vec::new(),
    };
    verification_runs(input, changed, &fallback)
        .into_iter()
        .map(|r| {
            let status = receipt_status(green, &r.key);
            (r.id, r.repo.id, status.to_owned())
        })
        .collect()
}

pub(crate) fn receipt_for(green: &BTreeMap<String, Value>, tree: &str) -> Value {
    let matching: Vec<&Value> = green.values().filter(|r| r.get("tree").and_then(Value::as_str) == Some(tree) && r.get("verdict").and_then(Value::as_str) == Some("green")).collect();
    matching.iter().find(|r| r.get("builtin").and_then(Value::as_bool) != Some(true)).or_else(|| matching.first()).map(|v| (*v).clone()).unwrap_or(Value::Null)
}

pub(crate) fn receipt_status(green: &BTreeMap<String, Value>, key: &str) -> &'static str {
    match green.get(key).and_then(|r| r.get("verdict")).and_then(Value::as_str) {
        Some("green") => "green",
        Some(crate::builtin::NOT_RUN) => crate::builtin::NOT_RUN,
        _ => "red",
    }
}

pub(crate) fn landing_evidence(items: &[String], green: &BTreeMap<String, Value>, repo_id: &str, tree: &str, reds: &[String]) -> String {
    if items.is_empty() {
        return crate::history::NO_VERIFICATION_NOTE.to_owned();
    }
    let status = |item: &str| receipt_status(green, &format!("verify:{item}:{repo_id}"));
    let names = |keep: &'static str| items.iter().filter(|i| status(i) == keep).map(String::as_str).collect::<Vec<_>>().join(", ");
    let green_items = names("green");
    let landed_red = reds.iter().filter(|r| items.iter().any(|i| crate::activities::red_item_name(r) == i.as_str())).cloned().collect::<Vec<_>>();
    if !landed_red.is_empty() {
        let mut parts: Vec<String> = Vec::new();
        if !green_items.is_empty() {
            parts.push(format!("{green_items} green"));
        }
        let not_run = names(crate::builtin::NOT_RUN);
        if !not_run.is_empty() {
            parts.push(format!("{not_run} not run: unknown to this control plane"));
        }
        parts.push(format!("landed red on a bot branch, on the landing receipt: {}", landed_red.join("; ")));
        return format!("verifications at tree {tree} after the rebase: {}", parts.join("; "));
    }
    if green_items.is_empty() {
        return format!("no verification ran at tree {tree}: {} not run: unknown to this control plane", names(crate::builtin::NOT_RUN));
    }
    let not_run = names(crate::builtin::NOT_RUN);
    if not_run.is_empty() {
        format!("verifications green at tree {tree}: {green_items}")
    } else {
        format!("verifications green at tree {tree}: {green_items}; {not_run} not run: unknown to this control plane")
    }
}

pub(crate) fn review_verifications(input: &TaskInput, changed: &BTreeMap<String, String>, green: &BTreeMap<String, Value>) -> Vec<ReviewVerification> {
    let fallback = match input.repos.first() {
        Some(r) => r.clone(),
        None => return Vec::new(),
    };
    verification_runs(input, changed, &fallback)
        .into_iter()
        .filter_map(|r| green.get(&r.key).map(|receipt| (r, receipt)))
        .map(|(r, receipt)| ReviewVerification {
            item: r.id,
            verdict: receipt.get("verdict").and_then(Value::as_str).unwrap_or("green").to_owned(),
            duration_s: receipt.get("elapsed_s").and_then(Value::as_f64).unwrap_or(0.0),
        })
        .collect()
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LandAttempt {
    Landed { sha: String, already: bool },
    Failed { reason: String, stale: bool },
}

impl LandAttempt {
    pub(crate) fn landed(out: &LandOut) -> Self {
        let sha = out.landed.get("commit").and_then(Value::as_str).unwrap_or("").to_owned();
        let receipt = out.receipt.get("receipt").unwrap_or(&out.receipt);
        let already = out.outcome == "already-landed" || receipt.get("detail").and_then(Value::as_str).is_some_and(|d| d.starts_with("already landed"));
        LandAttempt::Landed { sha, already }
    }
}

pub(crate) fn is_stale_base_refusal(message: &str) -> bool {
    message.contains("is not a descendant of") || message.contains("would not be a fast-forward")
}
