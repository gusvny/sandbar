use super::*;

#[allow(dead_code)]
pub(crate) fn verifications_for_changed<'a>(verifications: &'a [(String, String, String)], changed: &BTreeMap<String, String>) -> Vec<&'a (String, String, String)> {
    verifications.iter().filter(|(_, repo, _)| changed.contains_key(repo)).collect()
}

#[derive(Debug, Clone)]
pub(crate) struct VerificationRun {
    pub(crate) key: String,
    pub(crate) id: String,
    pub(crate) repo: RepoTarget,
    pub(crate) command: Option<String>,
    pub(crate) tool: Option<String>,
    pub(crate) timeout_s: u64,
    pub(crate) runtime: String,
}

pub(crate) fn verification_runs(input: &TaskInput, changed: &BTreeMap<String, String>, fallback: &RepoTarget) -> Vec<VerificationRun> {
    let mut out = Vec::new();
    for (id, pattern, command) in &input.verifications {
        let tool = input.verification_tools.get(id).cloned();
        let always = tool.as_deref() == Some(crate::builtin::FRONTMATTER);
        let targets: Vec<&RepoTarget> = if pattern == "*" {
            if changed.is_empty() {
                continue;
            }
            input.repos.iter().filter(|r| changed.contains_key(&r.id)).collect()
        } else {
            let mut v: Vec<&RepoTarget> = input.repos.iter().filter(|r| &r.id == pattern).collect();
            if v.is_empty() && &fallback.id == pattern {
                v.push(fallback);
            }
            v
        };
        for repo in targets {
            if pattern != "*" && !changed.contains_key(&repo.id) && !always {
                continue;
            }
            let timeout_s = if tool.as_deref().is_some_and(|t| crate::builtin::host_suite(t).is_none()) {
                crate::types::DEFAULT_VERIFY_TIMEOUT_S
            } else {
                input.verification_timeouts.get(id).copied().unwrap_or(crate::types::DEFAULT_VERIFY_TIMEOUT_S)
            };
            out.push(VerificationRun {
                key: format!("verify:{id}:{}", repo.id),
                id: id.clone(),
                repo: repo.clone(),
                command: (!command.trim().is_empty()).then(|| command.clone()),
                tool: tool.clone(),
                timeout_s,
                runtime: input.verification_runtimes.get(id).cloned().unwrap_or_else(|| crate::types::RUNTIME_HOST.to_owned()),
            });
        }
    }
    out
}

pub(crate) fn verify_input(input: &TaskInput, run: &VerificationRun, changed: &BTreeMap<String, String>) -> VerifyIn {
    let commit = changed.get(&run.repo.id).cloned().unwrap_or_else(|| run.repo.base_commit.clone());
    VerifyIn {
        task: input.task.clone(),
        item: run.id.clone(),
        repo: run.repo.clone(),
        commit,
        command: run.command.clone().unwrap_or_default(),
        tool: run.tool.clone(),
        workspace: input.workspace.clone(),
        timeout_s: run.timeout_s,
        runtime: run.runtime.clone(),
        run_dir: input.run_dir.clone(),
    }
}

pub(crate) fn merge_verify_commit(repo: &RepoTarget, changed: &BTreeMap<String, String>) -> String {
    changed.get(&repo.id).cloned().unwrap_or_else(|| repo.base_commit.clone())
}

pub(crate) fn verify_runs_again(e: &ActivityExecutionError) -> bool {
    !matches!(e, ActivityExecutionError::Cancelled(_)) && activity_message(e).to_lowercase().contains("heartbeat timeout")
}

fn receipt_red_names(receipt: &Value) -> Vec<String> {
    receipt
        .get("reds")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|r| r.get("name").and_then(Value::as_str).or_else(|| r.as_str()).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn red_reason(receipt: &Value, timeout_s: u64) -> String {
    let names = receipt_red_names(receipt);
    if names.iter().any(|n| n == "<timeout>") {
        return format!("<timeout after {timeout_s} s>");
    }
    if !names.is_empty() {
        return names.join(", ");
    }
    let error = receipt.get("error").and_then(Value::as_str).unwrap_or("").trim();
    if !error.is_empty() {
        return error.lines().next().unwrap_or(error).to_owned();
    }
    "red".to_owned()
}

pub(crate) fn verification_red_summary(item: &str, receipt: &Value, timeout_s: u64) -> String {
    format!("{item}: {}", red_reason(receipt, timeout_s))
}

fn output_tail(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}

pub(crate) fn verification_red_brief(item: &str, repo: &str, receipt: &Value, timeout_s: u64) -> String {
    let mut out = format!("{item} (repository {repo}): verdict red — {}", red_reason(receipt, timeout_s));
    let findings = receipt.get("findings").and_then(Value::as_array).cloned().unwrap_or_default();
    if !findings.is_empty() {
        out.push_str("\nFindings:");
        for f in &findings {
            let file = f.get("file").and_then(Value::as_str).unwrap_or("");
            let line = f.get("line").and_then(Value::as_u64).unwrap_or(0);
            let rule = f.get("rule").or_else(|| f.get("title")).and_then(Value::as_str).unwrap_or("finding");
            let text = f.get("excerpt").or_else(|| f.get("detail")).and_then(Value::as_str).unwrap_or("").trim();
            out.push_str(&format!("\n- {file}:{line} {rule} ({text})"));
        }
    } else {
        let detail = receipt.get("detail").and_then(Value::as_str).unwrap_or("");
        let tail = output_tail(detail);
        if !tail.is_empty() {
            out.push_str("\nOutput tail:");
            for line in tail.lines() {
                out.push_str(&format!("\n  {line}"));
            }
        }
    }
    out
}

pub(crate) fn verification_rework_spec(spec: &str, briefs: &[String]) -> String {
    let mut out = String::from(spec.trim_end());
    out.push_str("\n\nVerifications from the run just finished (every red item must be fixed):\n");
    for (i, b) in briefs.iter().enumerate() {
        out.push_str(&format!("\n{}. {b}\n", i + 1));
    }
    out.push_str("\nRun the same verification commands again before reporting done. Do not widen the scope beyond the spec and these failures.\n");
    out
}

pub(crate) fn unique(items: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    out
}
