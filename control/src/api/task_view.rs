use super::*;


pub(super) struct RowView {
pub(super)     view: Value,
pub(super)     approval: ApprovalView,
}

pub(super) async fn task_view(s: &Arc<ApiState>, t: &TaskRow, state: Option<&str>, wf_status: Option<&str>, wf: Option<&Value>, projects: &mut Projects, changes: bool) -> RowView {
    let acts = s.store.blocking().activities_of(&t.id).await.unwrap_or_default();
    task_view_acts(s, t, state, wf_status, wf, projects, changes, acts).await
}

pub(super) async fn task_view_acts(s: &Arc<ApiState>, t: &TaskRow, state: Option<&str>, wf_status: Option<&str>, wf: Option<&Value>, projects: &mut Projects, changes: bool, acts: Vec<crate::store::ActivityRow>) -> RowView {
    task_view_acts_with_prs(s, t, state, wf_status, wf, projects, changes, acts, None).await
}

pub(super) async fn task_view_acts_with_prs(s: &Arc<ApiState>, t: &TaskRow, state: Option<&str>, wf_status: Option<&str>, wf: Option<&Value>, projects: &mut Projects, changes: bool, acts: Vec<crate::store::ActivityRow>, preloaded_prs: Option<Value>) -> RowView {
    let (st, detail) = match (state, wf) {
        (Some(x), _) => (x.to_owned(), wf.cloned()),
        (None, _) => {
            let (a, b) = derive_state(s, t).await;
            (a, b)
        }
    };
    let live = match t.close_state {
        Some(_) => None,
        None if crate::live::open_round(&acts).is_none() => None,
        None => live_of(s, t).await,
    };
    let worktree = match t.close_state {
        Some(_) => None,
        None if !changes => None,
        None => worktree_state_of(s, t, crate::live::work_in_flight(&acts)).await,
    };
    let loaded = projects.of(&s.store, &t.project).await;
    let mut row = row_view(t, &st, wf_status, detail.as_ref(), &acts, loaded, live.as_ref(), worktree.as_deref(), changes);
    if t.close_state.is_none() && t.workflow == crate::types::MERGE_WORKFLOW_NAME {
        if let Some(ws) = loaded.map(|l| PathBuf::from(&l.workspace)) {
            let ticket = t.clone();
            let load = s.store.blocking().run(move |_| merge_load_at(&ws, &ticket)).await.unwrap_or_default();
            row.view["commits"] = json!(load.commits);
            row.view["distance"] = json!(load.distance);
        }
    }
    let tid = t.id.clone();
    let prs_fallback = preloaded_prs.clone().unwrap_or_else(|| json!([]));
    let (prs_value, jira_value) = s.store.blocking().run(move |store| {
        let prs = match &preloaded_prs {
            Some(v) => v.clone(),
            None => crate::pr_tracking::prs_json_for_task(store, &tid),
        };
        let jira = store.task_jira(&tid).ok().flatten();
        (prs, jira)
    }).await.unwrap_or_else(|_| (prs_fallback, None));
    row.view["prs"] = prs_value;
    row.view["jira"] = json!(jira_value);
    row
}

pub(crate) const MODEL_CHAIN_KEY: &str = "model_chain";

pub(super) fn row_view(t: &TaskRow, st: &str, wf_status: Option<&str>, detail: Option<&Value>, acts: &[crate::store::ActivityRow], loaded: Option<&LoadedProject>, live: Option<&crate::live::LiveRound>, worktree: Option<&[crate::live::WorktreeState]>, changes: bool) -> RowView {
    let slot_row = acts.iter().rev().find(|a| a.kind == "slot" && a.status.is_none());
    let queued = slot_row.is_some() && !matches!(st, "awaiting_ruling" | "closed" | "landed");
    let st = if queued { "queued" } else { st };
    let mut v = json!({
        "id": t.id, "project": t.project, "created_by": t.created_by, "owner": t.owner, "created_at": t.created_at,
        "tags": t.tags, "title": t.title, "desc": t.desc, "spec_files": t.spec_files,
        "model_overrides": t.model_overrides, "workflow": t.workflow, "workflow_id": t.workflow_id,
        "worktrees": t.worktrees, "rounds": t.rounds, "close_state": t.close_state, "modified_at": t.modified_at,
        "interrupts": t.interrupts,
        "state": st,
    });
    let warnings = task_warnings(t, loaded, acts);
    if !warnings.is_empty() {
        v["warnings"] = json!(warnings);
    }
    if let Some(d) = detail {
        v["detail"] = d["detail"].clone();
        v["reds"] = d["reds"].clone();
        for field in ["resuming", "cause"] {
            if let Some(x) = d.get(field).filter(|x| !x.is_null()) {
                v[field] = x.clone();
            }
        }
    }
    v["reason"] = json!(task_reason(acts));
    let slot_reason = detail
        .and_then(|d| d.get("slot"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| slot_row.and_then(|a| a.reason.clone()).filter(|r| !r.trim().is_empty()));
    if let Some(reason) = slot_reason {
        v["detail"] = json!(reason);
        v["reason"] = json!(reason);
        let mut slot = json!({"waiting": true, "reason": reason});
        if let Some(result) = slot_row.and_then(|a| a.result.as_ref()) {
            for field in ["running", "max", "place", "since"] {
                if let Some(x) = result.get(field) {
                    slot[field] = x.clone();
                }
            }
            slot["fronted"] = result.get("front").and_then(Value::as_array).and_then(|m| m.last()).cloned().unwrap_or(Value::Null);
        }
        v["slot"] = slot;
    }
    v[MODEL_CHAIN_KEY] = model_view(t, acts, loaded);
    if v.get("slot").is_none() {
        if let Some(step) = land_wait_step(&acts) {
            v["detail"] = json!(step);
        }
    }
    if t.close_state.is_some() {
        if let Some(err) = crate::history::history_error(acts) {
            v["history_error"] = json!(err);
        }
    }
    if let Some(w) = wf_status {
        v["workflow_status"] = json!(w);
    }
    if let Some(live) = live {
        v["live"] = serde_json::to_value(live).unwrap_or(Value::Null);
    }
    if let Some(worktree) = worktree {
        v["worktree"] = serde_json::to_value(worktree).unwrap_or(Value::Null);
        let checked = checked_commits(acts, loaded);
        if !checked.is_empty() {
            v["checked_commits"] = json!(checked);
        }
    }
    let approval = approval_of(t, st, detail, acts, loaded, changes);
    v["approval"] = serde_json::to_value(&approval).unwrap_or(Value::Null);
    RowView { view: v, approval }
}

fn checked_commits(acts: &[crate::store::ActivityRow], loaded: Option<&LoadedProject>) -> BTreeMap<String, String> {
    let repo_of_item: BTreeMap<String, String> = loaded
        .map(|l| l.project.verifications.iter().map(|v| (v.id.clone(), v.repo.clone().unwrap_or_default())).collect())
        .unwrap_or_default();
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for a in acts.iter().filter(|a| a.kind.starts_with("verify:")) {
        let id = a.kind.trim_start_matches("verify:");
        let result = a.result.as_ref();
        let repo = result
            .and_then(|r| r.get("repo"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| repo_of_item.get(id).cloned())
            .unwrap_or_default();
        let commit = result
            .and_then(|r| r.get("range"))
            .and_then(Value::as_str)
            .and_then(|r| r.rsplit_once(".."))
            .map(|(_, c)| c.trim().to_owned())
            .filter(|c| c.len() == 40 && c.chars().all(|x| x.is_ascii_hexdigit()));
        if repo.is_empty() {
            out.clear();
        } else if let Some(commit) = commit {
            out.insert(repo, commit);
        } else {
            out.remove(&repo);
        }
    }
    out
}

fn model_view(t: &TaskRow, acts: &[crate::store::ActivityRow], loaded: Option<&LoadedProject>) -> Value {
    let switches = crate::fallback::switches_of(acts);
    let used = crate::fallback::model_used(acts);
    let role = loaded.and_then(|l| l.project.roles.as_object()).and_then(|o| o.get(crate::roles::TASK_ROLE));
    let role_model = role.and_then(|r| r.get("model")).and_then(Value::as_str);
    let declared = crate::fallback::declared_model(crate::fallback::recorded_declared_model(acts), &t.model_overrides, role_model);
    let fallback: Vec<String> = role
        .and_then(|r| r.get("fallback"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    let rounds = crate::fallback::round_sources(acts, &declared);
    json!({"declared": declared, "used": used, "chain": crate::fallback::chain(&declared, &fallback), "switches": switches, "rounds": rounds})
}

async fn live_of(s: &Arc<ApiState>, t: &TaskRow) -> Option<crate::live::LiveRound> {
    let (store, data_dir, row) = (s.store.clone(), s.data_dir.clone(), t.clone());
    store.blocking().run(move |store| live_round_with_files(store, &data_dir, &row, false)).await.ok().flatten()
}

#[cfg(test)]
pub(crate) fn live_round(store: &Store, data_dir: &Path, t: &TaskRow) -> Option<crate::live::LiveRound> {
    live_round_with_files(store, data_dir, t, true)
}

pub(crate) fn live_round_with_files(store: &Store, data_dir: &Path, t: &TaskRow, include_files: bool) -> Option<crate::live::LiveRound> {
    let acts = store.activities_of(&t.id).ok()?;
    if crate::live::open_round(&acts).is_none() {
        return None;
    }
    let ws = store.project(&t.project).ok().flatten().map(|p| {
        let raw = PathBuf::from(p.workspace);
        raw.canonicalize().unwrap_or(raw)
    })?;
    crate::live::round_with_files(data_dir, &ws, t, &acts, chrono::Utc::now().timestamp_millis(), include_files)
}

async fn worktree_state_of(s: &Arc<ApiState>, t: &TaskRow, busy: bool) -> Option<Vec<crate::live::WorktreeState>> {
    let (store, row) = (s.store.clone(), t.clone());
    store.blocking().run(move |store| worktree_state(store, &row, busy)).await.ok().flatten()
}

pub(crate) fn worktree_state(store: &Store, t: &TaskRow, busy: bool) -> Option<Vec<crate::live::WorktreeState>> {
    let ws = store.project(&t.project).ok().flatten().map(|p| {
        let raw = PathBuf::from(p.workspace);
        raw.canonicalize().unwrap_or(raw)
    })?;
    Some(crate::live::worktree_state(&ws, t, busy))
}

pub(super) async fn get_task(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    let t = match s.store.blocking().task(&id).await {
        Ok(Some(t)) => t,
        Ok(None) => return err(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist")),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let wf_status = match &t.workflow_id {
        Some(w) => match s.temporal.get_workflow_handle::<Quickdev>(w.as_str()).describe(WorkflowDescribeOptions::default()).await {
            Ok(d) => Some(format!("{:?}", d.status())),
            Err(_) => Some("gone".to_owned()),
        },
        None => None,
    };
    let (state, detail) = derive_state(&s, &t).await;
    let RowView { mut view, approval } = task_view(&s, &t, Some(&state), wf_status.as_deref(), detail.as_ref(), &mut Projects::default(), true).await;
    if approval.decision.as_deref() == Some("approve") {
        if let Some(by) = &approval.actor {
            view["approved_by"] = json!(by);
        }
    }
    view["verifications"] = serde_json::to_value(&approval.verifications).unwrap_or_else(|_| json!([]));
    view["review"] = crate::review::review_json(&s.store.blocking().activities_of(&t.id).await.unwrap_or_default());
    view["notes"] = serde_json::to_value(s.store.blocking().notes_of(&t.id).await.unwrap_or_default()).unwrap_or_else(|_| json!([]));
    (StatusCode::OK, Json(view)).into_response()
}

pub(super) async fn post_note(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, headers: HeaderMap, Json(body): Json<PostNote>) -> Response {
    let actor = actor_from_headers(&headers);
    let text = body.text.trim();
    if text.is_empty() {
        return err(StatusCode::BAD_REQUEST, "note-blank", format!("a note needs a sentence; a blank note is refused"));
    }
    let Some(t) = s.store.blocking().task(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "task-not-found", format!("task {id:?} does not exist"));
    };
    if let Some(close) = &t.close_state {
        return err(StatusCode::CONFLICT, "task-closed", format!("task {id} is closed ({close}); a note is for an open task — reopening opens a new task carrying this one's subject"));
    }
    if let Some(fault) = authority_refusal(&actor, t.owner.as_deref(), t.workflow == crate::types::MERGE_WORKFLOW_NAME, &t.id, "note") {
        return fault.response();
    }
    let note = match s.store.blocking().append_note(&t.id, &actor, text).await {
        Ok(note) => note,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let notes = s.store.blocking().notes_of(&t.id).await.unwrap_or_default();
    s.events.push(&t.id, "task", json!({"state": "note", "actor": note.actor, "at": note.at, "text": note.text}));
    (StatusCode::OK, Json(json!({"id": t.id, "note": note, "notes": notes, "notice": NOTE_TAKES_EFFECT}))).into_response()
}

pub(crate) fn decision_from_activities(acts: &[crate::store::ActivityRow]) -> (Option<String>, Option<String>) {
    for a in acts.iter().rev() {
        if a.kind == "approval" {
            if let Some(r) = a.result.as_ref().filter(|r| r.get("decision").and_then(Value::as_str).is_some()) {
                return (
                    r.get("decision").and_then(Value::as_str).map(str::to_owned),
                    r.get("actor").and_then(Value::as_str).map(str::to_owned),
                );
            }
        }
        if a.kind == "close" {
            if let Some(actor) = a.result.as_ref().and_then(|r| r.get("actor")).and_then(Value::as_str) {
                return (Some("cancel".into()), Some(actor.to_owned()));
            }
        }
    }
    (None, None)
}

pub(super) fn said_by_run(wf_state: Option<&Value>) -> Option<WaitKind> {
    wf_state.and_then(|v| v.get("waiting_for")).and_then(Value::as_str).and_then(WaitKind::parse)
}

pub(crate) async fn said_by_the_run(s: &Arc<ApiState>, t: &TaskRow) -> Option<WaitKind> {
    said_by_run(derive_state(s, t).await.1.as_ref())
}

pub(super) fn open_wait(acts: &[crate::store::ActivityRow]) -> Option<usize> {
    let at = acts.iter().rposition(|a| a.kind == "approval")?;
    acts[at].status.is_none().then_some(at)
}

pub(super) fn waiting_round(acts: &[crate::store::ActivityRow]) -> Option<&crate::store::ActivityRow> {
    let at = open_wait(acts)?;
    let start = acts[..at].iter().rposition(|a| a.kind == "approval").map_or(0, |p| p + 1);
    acts[start..at].iter().rev().find(|a| matches!(a.kind.as_str(), "agent" | "review"))
}

pub(super) fn stopped_cause(row: &crate::store::ActivityRow) -> StopCause {
    let result = row.result.clone().unwrap_or(Value::Null);
    let report = result.get("report").cloned().unwrap_or(Value::Null);
    let mut cause = stop_cause(row.status.as_deref().unwrap_or(""), &report);
    if report.is_null() {
        if let Some(class) = result.get("cause").and_then(Value::as_str).and_then(RoundCause::parse) {
            cause.class = class;
        }
        if let Some(at) = result.get("reset_at").and_then(Value::as_str).filter(|at| !at.is_empty()) {
            cause.reset_at = Some(at.to_owned());
        }
    }
    cause
}

fn blocking_findings(row: &crate::store::ActivityRow) -> usize {
    let findings = crate::review::findings_of_row(row);
    if !findings.is_empty() {
        return findings.iter().filter(|f| f.blocking).count();
    }
    row.result.as_ref().and_then(|r| r.get("blocking")).and_then(Value::as_u64).unwrap_or(0) as usize
}

pub fn waiting_for(acts: &[crate::store::ActivityRow], run_says: Option<WaitKind>) -> Option<WaitKind> {
    if open_wait(acts).is_none() {
        return run_says;
    }
    if run_says == Some(WaitKind::Rebase) {
        return Some(WaitKind::Rebase);
    }
    if red_after_landing(acts) {
        return Some(WaitKind::Rework);
    }
    if run_says == Some(WaitKind::Rework) {
        if let Some(at) = open_wait(acts) {
            let start = acts[..at].iter().rposition(|a| a.kind == "approval").map_or(0, |p| p + 1);
            if a_verification_is_still_red(&acts[start..at]) {
                return Some(WaitKind::Rework);
            }
        }
    }
    match waiting_round(acts) {
        Some(row) if row.status.as_deref() != Some("done") => Some(WaitKind::Round),
        Some(row) if row.kind == "review" && blocking_findings(row) > 0 => Some(WaitKind::Rework),
        Some(row) if row.kind == "review" => Some(WaitKind::Approval),
        _ => run_says.or(Some(WaitKind::Approval)),
    }
}

pub(crate) fn red_after_landing(acts: &[crate::store::ActivityRow]) -> bool {
    let Some(at) = open_wait(acts) else { return false };
    let since = acts[..at].iter().rposition(|a| matches!(a.kind.as_str(), "agent" | "review")).map_or(0, |p| p + 1);
    let Some(first) = acts[since..at].iter().position(|a| a.kind == "rebase") else { return false };
    a_verification_is_still_red(&acts[since + first..at])
}

fn a_verification_is_still_red(rows: &[crate::store::ActivityRow]) -> bool {
    let mut judged: Vec<&str> = Vec::new();
    rows.iter().rev().any(|a| {
        if !a.kind.starts_with("verify:") || judged.contains(&a.kind.as_str()) {
            return false;
        }
        judged.push(&a.kind);
        crate::activities::verify_row_is_red(a)
    })
}

fn approval_of(t: &TaskRow, state: &str, wf_state: Option<&Value>, acts: &[crate::store::ActivityRow], loaded: Option<&LoadedProject>, changes: bool) -> ApprovalView {
    let mut view = ApprovalView { required: false, waiting: false, waiting_for: None, stop: None, reason: None, rebased_onto: None, actor: None, decision: None, changes: Vec::new(), verifications: Vec::new() };
    (view.decision, view.actor) = decision_from_activities(acts);
    view.waiting = state == "awaiting_ruling";
    if view.waiting {
        view.waiting_for = waiting_for(acts, said_by_run(wf_state)).map(|k| k.as_str().to_owned());
        if view.waiting_for.as_deref() == Some(WaitKind::ROUND) {
            view.stop = waiting_round(acts).map(stopped_cause);
        }
    }
    if view.waiting {
        view.reason = task_reason(acts);
    }
    view.rebased_onto = acts.iter().rev().find(|a| a.kind == "rebase" && a.status.as_deref() == Some("rebased")).and_then(|a| a.result.as_ref()).and_then(|r| r.get("onto").and_then(Value::as_str).map(str::to_owned));
    let Some(loaded) = loaded else { return view };
    let Some(def) = loaded.project.workflows.get(&t.workflow) else { return view };
    view.required = def.approves_landing();
    let repo_of_item: std::collections::BTreeMap<String, String> = loaded.project.verifications.iter().map(|v| (v.id.clone(), v.repo.clone().unwrap_or_default())).collect();
    let mut round = 1i64;
    view.verifications = acts.iter().filter_map(|a| {
        if a.kind == "agent" && a.status.as_deref() == Some("done") {
            round = a.round.unwrap_or(round).max(1);
        }
        if !a.kind.starts_with("verify:") {
            return None;
        }
        let id = a.kind.trim_start_matches("verify:").to_owned();
        let result = a.result.clone().unwrap_or(Value::Null);
        let repo = result.get("repo").and_then(Value::as_str).map(str::to_owned).or_else(|| repo_of_item.get(&id).cloned()).unwrap_or_default();
        let findings = result.get("findings").cloned().unwrap_or_else(|| json!([]));
        let error = result.get("error").cloned().unwrap_or(Value::Null);
        Some(json!({"id": id, "repo": repo, "round": round, "status": a.status.clone().unwrap_or_default(), "findings": findings, "error": error, "reason": a.reason, "runtime": result.get("runtime").cloned().unwrap_or(Value::Null), "sandbox": result.get("sandbox").cloned().unwrap_or(Value::Null)}))
    }).collect();
    if !changes || !(view.required || view.waiting || t.close_state.is_none()) {
        return view;
    }
    let ws = PathBuf::from(&loaded.workspace);
    let mut targets = Vec::new();
    for w in t.worktrees.as_array().map(|a| a.iter().collect::<Vec<_>>()).unwrap_or_default() {
        let (Some(repo), Some(branch), Some(base)) = (w.get("repo").and_then(Value::as_str), w.get("branch").and_then(Value::as_str), w.get("base_commit").and_then(Value::as_str)) else { continue };
        let wt = crate::types::task_worktree_dir(&ws.join(".sandbar/runs").join(&t.id), &t.id, repo);
        targets.push(crate::types::RepoTarget { id: repo.to_owned(), branch: branch.to_owned(), mode: String::new(), base_commit: base.to_owned(), worktree: wt.to_string_lossy().into_owned() });
    }
    if let Ok(c) = crate::activities::changes_of(&targets) {
        view.changes = c;
    }
    view
}

pub async fn approval_view(s: &Arc<ApiState>, t: &TaskRow, state: &str, wf_state: Option<&Value>) -> ApprovalView {
    let acts = s.store.blocking().activities_of(&t.id).await.unwrap_or_default();
    let loaded = s.store.blocking().run({ let name = t.project.clone(); move |store| load_project(store, &name) }).await.ok().flatten();
    approval_of(t, state, wf_state, &acts, loaded.as_ref(), true)
}

fn task_warnings(t: &TaskRow, loaded: Option<&LoadedProject>, acts: &[crate::store::ActivityRow]) -> Vec<String> {
    let mut out = checkout_warnings(acts);
    let Some(loaded) = loaded else { return out };
    let version = crate::version();
    if loaded.project.unknown_workflow(&t.workflow).is_some() {
        out.push(crate::builtin::unknown_warning("workflow", &t.workflow, version));
    }
    let repos: Vec<String> = t.worktrees.as_array().map(|a| a.iter().filter_map(|w| w.get("repo").and_then(Value::as_str).map(str::to_owned)).collect()).unwrap_or_default();
    out.extend(loaded.project.unknown_verifications_for(&repos).iter().map(|u| crate::builtin::unknown_warning(u.kind, &u.id, version)));
    out
}

fn checkout_warnings(acts: &[crate::store::ActivityRow]) -> Vec<String> {
    let mut per_repo: Vec<(String, Option<String>)> = Vec::new();
    for act in acts {
        let Some(result) = act.result.as_ref() else { continue };
        match act.kind.as_str() {
            "land" => {
                if result.get("main_checkout_not_on_branch").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let repo = result.get("repo").and_then(Value::as_str).unwrap_or("").to_owned();
                match result.get("main_checkout_warning").and_then(Value::as_str) {
                    Some(w) if an_earlier_row_says_the_checkout_is_not_on_the_branch(w) => {}
                    warning => remember_checkout(&mut per_repo, repo, warning.map(str::to_owned)),
                }
            }
            "merge" => {
                for entry in result.get("main_checkouts").and_then(Value::as_array).cloned().unwrap_or_default() {
                    let repo = entry.get("repo").and_then(Value::as_str).unwrap_or("").to_owned();
                    match entry.get("warning").and_then(Value::as_str) {
                        Some(w) if an_earlier_row_says_the_checkout_is_not_on_the_branch(w) => {}
                        warning => remember_checkout(&mut per_repo, repo, warning.map(str::to_owned)),
                    }
                }
            }
            _ => {}
        }
    }
    per_repo.into_iter().filter_map(|(repo, warning)| warning.filter(|w| !w.trim().is_empty()).map(|w| format!("{repo}: {w}"))).collect()
}

fn an_earlier_row_says_the_checkout_is_not_on_the_branch(warning: &str) -> bool {
    warning.starts_with("main checkout NOT refreshed: not on branch ")
}

fn remember_checkout(per_repo: &mut Vec<(String, Option<String>)>, repo: String, warning: Option<String>) {
    per_repo.retain(|(r, _)| *r != repo);
    per_repo.push((repo, warning));
}

pub(super) async fn get_activities(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    let acts = match s.store.blocking().activities_of(&id).await {
        Ok(a) => a,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    Json(json!(acts)).into_response()
}
