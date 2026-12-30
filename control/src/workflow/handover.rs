use super::*;

fn handover_round_fact(row: &crate::store::ActivityRow) -> Value {
    let result = row.result.as_ref();
    let reported = matches!(row.status.as_deref(), Some("done" | "blocked"));
    json!({
        "round": row.round,
        "status": row.status,
        "rework": result.and_then(|r| r.get("rework")),
        "commit": result.and_then(|r| r.get("commit")),
        "reason": row.reason,
        "report": if reported { result.and_then(|r| r.get("report")) } else { None },
    })
}

fn handover_check_fact(row: &crate::store::ActivityRow) -> Value {
    let result = row.result.as_ref();
    json!({
        "item": row.kind.strip_prefix("verify:").unwrap_or(row.kind.as_str()),
        "repo": result.and_then(|r| r.get("repo")),
        "verdict": row.status,
        "reason": row.reason,
        "reds": result.and_then(|r| r.get("reds")),
        "findings": result.and_then(|r| r.get("findings")),
        "error": result.and_then(|r| r.get("error")),
    })
}

fn handover_review_facts(acts: &[crate::store::ActivityRow]) -> Vec<Value> {
    let review_rows: Vec<usize> = acts.iter().enumerate().filter(|(_, row)| row.kind == "review").map(|(at, _)| at).collect();
    crate::review::review_rounds(acts)
        .into_iter()
        .enumerate()
        .map(|(n, view)| {
            let after = review_rows.get(n).map(|at| &acts[at + 1..]).unwrap_or(&[]);
            let mut round = json!(view);
            if let Some(findings) = round["findings"].as_array_mut() {
                for finding in findings {
                    let title = finding["title"].as_str().unwrap_or("");
                    let answered = after.iter().find(|row| row.kind == "agent" && crate::review::answers_of_row(row).iter().any(|a| a.title == title)).and_then(|row| row.round);
                    finding["answer_round"] = json!(answered);
                }
            }
            round
        })
        .collect()
}

pub fn handover_record(acts: &[crate::store::ActivityRow], notes: &[crate::store::TaskNoteRow]) -> Value {
    json!({
        "rounds": acts.iter().filter(|row| row.kind == "agent").map(handover_round_fact).collect::<Vec<_>>(),
        "checks": acts.iter().filter(|row| row.kind.starts_with("verify:")).map(handover_check_fact).collect::<Vec<_>>(),
        "reviews": handover_review_facts(acts),
        "notes": serde_json::to_value(notes).unwrap_or_else(|_| json!([])),
    })
}
