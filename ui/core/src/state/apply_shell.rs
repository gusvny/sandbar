use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::Start => {
            if state.started {
                return fx;
            }
            state.started = true;
            fx.push(Effect::LoadProjects);
            fx.push(Effect::LoadStatus);
            fx.push(Effect::LoadModels);
            fx.push(Effect::LoadSettings);
            fx.push(Effect::ProbeOwnerChange);
            fx.push(Effect::PollEvents(state.since));
        }
        Msg::Tick => {
            fx.push(Effect::LoadStatus);
            fx.push(Effect::LoadProjects);
            for p in state.projects.iter().map(|p| p.id.clone()) {
                fx.push(Effect::LoadTasks(p.clone()));
                fx.push(Effect::LoadBots(p));
            }
            if let Some(sel) = state.selected_id() {
                fx.push(Effect::LoadSessions(sel.clone()));
                if let Some(id) = state.open_bot_session(&sel) {
                    fx.push(Effect::LoadSubscriptions(id));
                }
                if state.rail == RailTab::Knowledge {
                    fx.push(Effect::LoadKnowledge(sel));
                }
            }
            let shown = state.shown_task();
            for (id, tt) in state.task_tabs.clone() {
                if shown.as_deref() != Some(id.as_str()) {
                    continue;
                }
                if tt.detail.as_ref().is_none_or(|d| d.task.is_open()) {
                    fx.push(Effect::LoadTask(id.clone()));
                    fx.push(Effect::LoadActivities(id.clone()));
                    if let Some(d) = tt.detail.as_ref() {
                        for c in &d.task.worktrees_repos() {
                            fx.push(Effect::LoadDiff(id.clone(), c.clone()));
                        }
                    }
                }
            }
            fx.extend(apply_gateway::ask_when_open(state));
            let mut follow: Vec<String> = state.chat.values()
                .filter(|c| c.loaded && !c.ended && c.streaming && !c.turn.attached && c.turn.is_running())
                .filter_map(|c| c.session_id.clone())
                .collect();
            follow.sort();
            follow.dedup();
            for sid in follow {
                fx.push(Effect::LoadSession(sid));
            }
            let mut tail_refresh: Vec<(String, String)> = state.chat.iter()
                .filter(|(_, c)| c.loaded && !c.ended && !c.streaming && c.tail_refresh_pending && c.tail_refresh_left > 0 && super::chat::live_assistant_unrecorded(c))
                .filter_map(|(k, c)| c.session_id.clone().map(|sid| (k.clone(), sid)))
                .collect();
            tail_refresh.sort();
            tail_refresh.dedup();
            for (key, sid) in tail_refresh {
                if let Some(c) = state.chat.get_mut(&key) {
                    c.tail_refresh_left -= 1;
                    fx.push(Effect::LoadSession(sid));
                }
            }
            state.unchanged = true;
        }
        Msg::ModelsLoaded(res) => match res {
            Ok(ms) => {
                state.models = ms;
                state.models_error = false;
            }
            Err(_) => state.models_error = true,
        },
        Msg::OwnerChangeProbed(res) => {
            state.owner_change = match res {
                Ok(ok) => Some(ok),
                Err(_) => Some(false),
            };
        }
        Msg::BotsLoaded(project, res) => match res {
            Ok(bots) => {
                let same = state.bots_known.contains(&project) && state.bots.get(&project) == Some(&bots);
                state.bots_known.insert(project.clone());
                state.bots.insert(project, bots);
                if same {
                    state.unchanged = true;
                }
            }
            Err(e) => {
                let route_missing = matches!(e, crate::api::ApiError::Refused { status: 404 | 405, .. });
                if route_missing || !(state.bots_known.contains(&project) && state.bots.contains_key(&project)) {
                    state.bots_known.remove(&project);
                    state.bots.remove(&project);
                }
                state.unchanged = true;
            }
        },
        Msg::SetAppearance(a) => {
            state.cfg.appearance = a;
            fx.push(Effect::SaveConfig);
        }
        Msg::SettingsSection(section) => {
            if let Some(Sheet::Settings { section: s }) = state.sheet.as_mut() {
                *s = section;
            }
            if section == SettingsSection::Bots {
                fx.push(Effect::LoadSettings);
            }
            fx.extend(apply_gateway::ask_when_open(state));
        }
        Msg::SetModel(id, model) => {
            let model = model.trim().to_owned();
            if model.is_empty() {
                return fx;
            }
            if let Some(c) = state.chat.values_mut().find(|c| c.session_id.as_deref() == Some(id.as_str())) {
                c.model = Some(model.clone());
                c.model_changing = true;
            }
            fx.push(Effect::SetModel(id, model));
        }
        Msg::ModelSet(id, res) => {
            let Some(c) = state.chat.values_mut().find(|c| c.session_id.as_deref() == Some(id.as_str())) else { return fx };
            c.model_changing = false;
            match res {
                Ok(v) => {
                    if let Some(m) = v.get("model").and_then(Value::as_str) {
                        c.model = Some(m.to_owned());
                    }
                }
                Err(e) => {
                    c.turn_error = Some(plain_error(&e));
                    c.turn_full = false;
                    fx.push(Effect::LoadSession(id));
                }
            }
        }
        Msg::SetPermission(id, permission) => {
            if !crate::permission::is_permission(&permission) {
                return fx;
            }
            let current = state.chat.values().find(|c| c.session_id.as_deref() == Some(id.as_str())).and_then(|c| c.permission.clone());
            if permission == crate::permission::FULL_ACCESS && current.as_deref() != Some(crate::permission::FULL_ACCESS) && !state.full_access_confirmed.contains(&id) {
                state.set_sheet(Some(Sheet::ConfirmFullAccess { id }));
                state.menu = None;
                return fx;
            }
            fx.push(Effect::SetPermission(id, permission));
        }
        Msg::PermissionSet(id, res) => {
            let Some(c) = state.chat.values_mut().find(|c| c.session_id.as_deref() == Some(id.as_str())) else { return fx };
            match res {
                Ok(v) => c.permission = v.get("permission").and_then(Value::as_str).map(str::to_owned),
                Err(e) => {
                    c.turn_error = Some(plain_error(&e));
                    c.turn_full = false;
                    fx.push(Effect::LoadSession(id));
                }
            }
        }
        Msg::Noop => {}
        Msg::LiveLayout { project, session, viewport, blocks } => {
            if state.selected_id().as_deref() == Some(project.as_str()) && state.chat_open.get(&project) == session.as_ref() && matches!(state.active_of(&project), CentreTab::Chat) {
                crate::livehtml::layout(&mut state.live, (project, session), viewport, &blocks);
            }
        }
        Msg::LiveAttachFailed(key) => {
            state.live.failed.insert(key);
        }
        Msg::LiveWheel(_) | Msg::LiveNavigate { .. } => {}
        Msg::LiveEscape => state.live.focus_composer = true,
        Msg::LiveTooltip(shown) => state.live.tooltip = shown,
        Msg::OpenLive(key) => {
            if let Some(p) = state.selected_id() {
                if let Some(project) = state.project(&p) {
                    let items = &state.chat(&p).items;
                    if let Some(block) = crate::livehtml::blocks(items, std::path::Path::new(&project.workspace)).into_iter().find(|b| b.key == key) {
                        fx.push(Effect::OpenExternal(match &block.source {
                            crate::livehtml::Source::File(path) => crate::livehtml::Open::Path(path.clone()),
                            crate::livehtml::Source::Inline(html) => crate::livehtml::Open::Html(key, html.clone()),
                        }));
                    }
                }
            }
        }
        Msg::OpenExternal(url) => fx.push(Effect::OpenExternal(crate::livehtml::Open::Url(url))),
        Msg::OpenPath(path) => fx.push(Effect::OpenExternal(crate::livehtml::Open::Path(std::path::PathBuf::from(path)))),
        Msg::RevealPath(path) => fx.push(Effect::OpenExternal(crate::livehtml::Open::Reveal(std::path::PathBuf::from(path)))),
        Msg::CopyPath(_) | Msg::PictureRead(..) | Msg::FilePictureRead(..) => {}
        Msg::SaveFileAs(path, name) => fx.push(Effect::SaveFileAs(path, name)),
        Msg::ConfigSaved => {}
        Msg::StatusLoaded(res, raw) => {
            let health = state.health.clone();
            let version = state.version.clone();
            let build = state.version_build.clone();
            state.health.checking = false;
            state.health.raw = raw;
            state.health.health = match res {
                Ok(s) => {
                    state.version = s.version.clone();
                    state.version_build = s.build.clone();
                    if s.all_green() { Health::Ok } else { Health::Degraded(s.failing_parts().into_iter().map(str::to_owned).collect()) }
                }
                Err(_) => Health::Unreachable(String::new()),
            };
            if state.health == health && state.version == version && state.version_build == build {
                state.unchanged = true;
            }
        }
        Msg::ToggleHealthDetails => state.health.show_details = !state.health.show_details,
        Msg::SettingsLoaded(res) => match res {
            Ok(settings) => {
                state.settings_known = true;
                state.settings = settings;
                state.reopen_at_problem = None;
            }
            Err(_) => state.settings_known = false,
        },
        Msg::SetAutoReopen(on) => {
            state.settings.bot_auto_reopen = on;
            state.reopen_at = None;
            state.reopen_at_problem = None;
            fx.push(Effect::SaveSettings(crate::settings::Settings::switch_patch(on)));
        }
        Msg::SetAutoApproveMerges(on) => {
            state.settings.auto_approve_merges = on;
            fx.push(Effect::SaveSettings(crate::settings::Settings::auto_approve_patch(on)));
        }
        Msg::ReopenAtTyped(text) => {
            state.reopen_at = Some(text);
            state.reopen_at_problem = None;
        }
        Msg::ReopenAtSet => {
            let Some(text) = state.reopen_at.clone() else { return fx };
            match crate::settings::threshold_of(&text) {
                Ok(tokens) => {
                    state.reopen_at = None;
                    state.reopen_at_problem = None;
                    if tokens != state.settings.bot_reopen_at_tokens {
                        state.settings.bot_reopen_at_tokens = tokens;
                        fx.push(Effect::SaveSettings(crate::settings::Settings::threshold_patch(tokens)));
                    }
                }
                Err(problem) => state.reopen_at_problem = Some(problem),
            }
        }
        Msg::SettingsKept(res) => match res {
            Ok(settings) => {
                state.settings_known = true;
                state.settings = settings;
                state.reopen_at = None;
                state.reopen_at_problem = None;
            }
            Err(e) => {
                state.notice = Some(Notice { text: plain_error(&e) });
                fx.push(Effect::LoadSettings);
            }
        },
        Msg::HealthRetry => {
            if !state.health.checking {
                state.health.checking = true;
                fx.push(Effect::LoadStatus);
                fx.push(Effect::LoadProjects);
            }
        }
        _ => {}
    }
    fx
}
