use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::TaskCreated(res) => {
            match res {
                Ok(t) => {
                    state.set_sheet(None);
                    let project = t.project.clone();
                    let entry = state.tasks.entry(project.clone()).or_default();
                    match entry.iter_mut().find(|x| x.id == t.id) {
                        Some(x) => *x = t.clone(),
                        None => entry.insert(0, t.clone()),
                    }
                    state.open_tab(&project, CentreTab::Task(t.id.clone()));
                    fx.push(Effect::LoadTask(t.id.clone()));
                    fx.push(Effect::LoadActivities(t.id.clone()));
                }
                Err(e) => {
                    if let Some(Sheet::NewTask { error, .. }) | Some(Sheet::Land { error, .. }) = state.sheet.as_mut() {
                        *error = Some(e.to_string());
                    } else {
                        state.notice = Some(Notice { text: e.to_string() });
                    }
                }
            }
        }
        Msg::TaskLoaded(id, res) => {
            let row_before = state.task(&id);
            let stored = state.task_tabs.get(&id).and_then(|tt| tt.detail.clone());
            let showed_error = state.task_tabs.get(&id).is_some_and(|tt| tt.error.is_some());
            let tt = state.task_tabs.entry(id.clone()).or_default();
            tt.loading = false;
            match *res {
                Ok(mut d) => {
                    tt.error = None;
                    let first = tt.detail.is_none();
                    if let Some(old) = tt.detail.as_ref() {
                        if old.task.live == d.task.live && old.task.live_at_ms != 0 {
                            d.task.live_at_ms = old.task.live_at_ms;
                        }
                    }
                    stamp_live(std::slice::from_mut(&mut d.task), now_ms());
                    set_pane_default(tt, &d.task, d.reason.as_deref());
                    if state.cfg.unfold && first {
                        tt.review_open = (0..d.review.as_ref().map_or(0, |r| r.findings.len())).collect();
                        tt.review_history_open = true;
                    }
                    let was_waiting = tt.detail.as_ref().is_some_and(|x| x.task.approval.as_ref().is_some_and(|a| a.waiting));
                    tt.detail = Some(d.clone());
                    let now_closed = !d.task.is_open();
                    if let Some(ts) = state.tasks.get_mut(&d.task.project) {
                        match ts.iter_mut().find(|t| t.id == d.task.id) {
                            Some(t) => {
                                if !d.task.state.is_empty() {
                                    t.state = d.task.state.clone();
                                }
                                t.close_state = d.task.close_state.clone();
                                t.approval = d.task.approval.clone();
                                t.owner = d.task.owner.clone();
                                if d.reason.is_some() {
                                    t.reason = d.reason.clone();
                                }
                                t.modified_at = d.task.modified_at.clone();
                                t.live = d.task.live.clone();
                                t.live_at_ms = d.task.live_at_ms;
                                t.warnings = d.task.warnings.clone();
                            }
                            None => ts.insert(0, d.task.clone()),
                        }
                    }
                    for c in d.task.worktrees_repos() {
                        let need = first || !now_closed || was_waiting || tt.diffs.get(&c).is_none_or(|r| r.is_err());
                        if need {
                            fx.push(Effect::LoadDiff(id.clone(), c.clone()));
                        }
                    }
                    let row_after = state.task(&id);
                    if !showed_error && stored.as_ref() == state.task_tabs.get(&id).and_then(|tt| tt.detail.as_ref()) && row_before == row_after {
                        state.unchanged = true;
                    }
                }
                Err(e) => {
                    tt.error = Some(plain_error(&e));
                    for repo in state.task(&id).map(|t| t.worktrees_repos()).unwrap_or_default() {
                        if state.task_tabs.get(&id).is_none_or(|t| !t.diffs.contains_key(&repo)) {
                            fx.push(Effect::LoadDiff(id.clone(), repo));
                        }
                    }
                }
            }
        }
        Msg::DiffLoaded(id, repo, res) => {
            let loaded = res.map_err(|e| plain_error(&e));
            let tt = state.task_tabs.entry(id).or_default();
            let same = tt.diffs.get(&repo) == Some(&loaded);
            tt.diffs.insert(repo, loaded);
            if same {
                state.unchanged = true;
            }
        }
        Msg::ActivitiesLoaded(id, res) => {
            match res {
                Ok(a) => {
                    let tt = state.task_tabs.entry(id.clone()).or_default();
                    if tt.activities == a {
                        state.unchanged = true;
                    } else {
                        tt.activities = a;
                    }
                }
                Err(_) => {}
            }
            fx.push(Effect::LoadUsage(id));
        }
        Msg::UsageLoaded(id, res) => match res {
            Ok(u) => {
                let tt = state.task_tabs.entry(id).or_default();
                if tt.usage.as_ref() == Some(&u) {
                    state.unchanged = true;
                } else {
                    tt.usage = Some(u);
                }
            }
            Err(_) => state.unchanged = true,
        },
        Msg::Decided(id, res) => {
            let tt = state.task_tabs.entry(id.clone()).or_default();
            tt.deciding = false;
            match *res {
                Ok(d) => {
                    tt.rejected = d.rejected;
                    set_pane_default(tt, &d.task, d.reason.as_deref());
                    tt.detail = Some(d.clone());
                    tt.error = None;
                    if let Some(ts) = state.tasks.get_mut(&d.task.project) {
                        if let Some(t) = ts.iter_mut().find(|t| t.id == d.task.id) {
                            t.state = d.task.state.clone();
                            t.close_state = d.task.close_state.clone();
                            t.approval = d.task.approval.clone();
                            t.owner = d.task.owner.clone();
                            t.warnings = d.task.warnings.clone();
                        }
                    }
                    fx.push(Effect::LoadActivities(id.clone()));
                    fx.push(Effect::LoadDiff(id.clone(), d.task.worktrees_repos().first().cloned().unwrap_or_default()));
                    fx.push(Effect::LoadTasks(d.task.project.clone()));
                }
                Err(e) => tt.error = Some(e.to_string()),
            }
        }
        Msg::Approve(id) => {
            let tt = state.task_tabs.entry(id.clone()).or_default();
            if tt.deciding {
                return fx;
            }
            tt.deciding = true;
            tt.error = None;
            fx.push(Effect::Approve(id));
        }
        Msg::Continue(id) => {
            let tt = state.task_tabs.entry(id.clone()).or_default();
            if tt.deciding {
                return fx;
            }
            tt.deciding = true;
            tt.error = None;
            fx.push(Effect::Continue(id));
        }
        Msg::Continued(id, res) => {
            let tt = state.task_tabs.entry(id.clone()).or_default();
            tt.deciding = false;
            match *res {
                Ok(d) => {
                    set_pane_default(tt, &d.task, d.reason.as_deref());
                    tt.detail = Some(d.clone());
                    tt.error = None;
                    if let Some(ts) = state.tasks.get_mut(&d.task.project) {
                        if let Some(t) = ts.iter_mut().find(|t| t.id == d.task.id) {
                            t.state = d.task.state.clone();
                            t.close_state = d.task.close_state.clone();
                            t.approval = d.task.approval.clone();
                        }
                    }
                    fx.push(Effect::LoadActivities(id.clone()));
                    fx.push(Effect::LoadTasks(d.task.project.clone()));
                }
                Err(e) => tt.error = Some(e.to_string()),
            }
        }
        Msg::Reject(id, reason) => {
            let reason = reason.trim().to_owned();
            if reason.is_empty() {
                if let Some(Sheet::Reject { error, .. }) = state.sheet.as_mut() {
                    *error = Some(String::new());
                }
                return fx;
            }
            state.set_sheet(None);
            let tt = state.task_tabs.entry(id.clone()).or_default();
            tt.deciding = true;
            tt.error = None;
            fx.push(Effect::Reject(id, reason));
        }
        Msg::Canceled(id, res) => {
            let tt = state.task_tabs.entry(id.clone()).or_default();
            match res {
                Ok(v) => {
                    let close = v.get("close_state").and_then(Value::as_str).unwrap_or("canceled").to_owned();
                    if let Some(d) = tt.detail.as_mut() {
                        d.task.close_state = Some(close.clone());
                        d.task.state = "closed".into();
                        d.reason = v.get("reason").and_then(Value::as_str).map(str::to_owned);
                    }
                    if let Some(d) = tt.detail.clone() {
                        set_pane_default(tt, &d.task, d.reason.as_deref());
                    }
                    if let Some(t) = state.tasks.values_mut().flatten().find(|t| t.id == id) {
                        t.close_state = Some(close);
                        t.state = "closed".into();
                    }
                    fx.push(Effect::LoadActivities(id.clone()));
                }
                Err(e) => tt.error = Some(e.to_string()),
            }
        }
        Msg::CancelTask(id) => fx.push(Effect::CancelTask(id)),
        Msg::FrontTask(id) => fx.push(Effect::FrontTask(id)),
        Msg::Fronted(id, res) => {
            let tt = state.task_tabs.entry(id.clone()).or_default();
            match res {
                Ok(v) => {
                    tt.error = None;
                    fx.push(Effect::LoadTask(id.clone()));
                    if let Some(project) = v.get("project").and_then(Value::as_str) {
                        fx.push(Effect::LoadTasks(project.to_owned()));
                    }
                }
                Err(e) => tt.error = Some(e.to_string()),
            }
        }
        Msg::ToggleFinding(id, i) => {
            let tt = state.task_tabs.entry(id).or_default();
            if !tt.review_open.remove(&i) {
                tt.review_open.insert(i);
            }
        }
        Msg::ToggleReviewNotes(id) => {
            let tt = state.task_tabs.entry(id).or_default();
            tt.review_notes_open = !tt.review_notes_open;
        }
        Msg::ToggleReviewHistory(id) => {
            let tt = state.task_tabs.entry(id).or_default();
            tt.review_history_open = !tt.review_history_open;
        }
        Msg::ToggleChecksEarlier(id) => {
            let tt = state.task_tabs.entry(id).or_default();
            tt.checks_earlier_open = !tt.checks_earlier_open;
        }
        Msg::SelectTaskTab(id, pane) => {
            let phase = state.task(&id).map(|t| crate::taskpane::phase(&t, state.task_tabs.get(&id).and_then(TaskTab::reason).as_deref()));
            let tt = state.task_tabs.entry(id).or_default();
            tt.pane = Some(pane);
            if tt.pane_phase.is_none() {
                tt.pane_phase = phase;
            }
        }
        Msg::SelectDiffRepo(id, repo) => state.task_tabs.entry(id).or_default().diff_repo = Some(repo),
        Msg::ReopenTask(id) => {
            if let Some(t) = state.task(&id) {
                state.set_sheet(Some(Sheet::NewTask { title: t.title.clone(), desc: t.desc.clone(), workflow: None, error: None }));
            }
        }
        Msg::SelectDiffFile(id, repo, path) => {
            state.task_tabs.entry(id).or_default().diff_file.insert(repo, path);
        }
        _ => {}
    }
    fx
}
