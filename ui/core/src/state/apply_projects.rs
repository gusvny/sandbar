use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::ProjectsLoaded(res) => match res {
            Ok(ps) => {
                let same = state.projects_error.is_none() && state.projects == ps && state.wants.is_none();
                state.projects_error = None;
                if let Some(w) = state.wants.take() {
                    let mut pre = Vec::new();
                    if let Some(p) = w.project.clone().filter(|p| ps.iter().any(|x| &x.id == p)) {
                        pre.push(Msg::SelectProject(p.clone()));
                        if let Some(r) = w.rail {
                            pre.push(Msg::ShowRail(r));
                        }
                        if let Some(id) = w.session.clone() {
                            state.pending_say = w.say.clone();
                            state.chat_wants_expand = w.say.is_some();
                            state.pending_draft = w.draft.clone();
                            state.pending_paste = w.paste.clone().map(|b| (p.clone(), b));
                            pre.push(Msg::PickSession(p.clone(), id));
                        }
                        if let Some(id) = w.task {
                            pre.push(Msg::OpenTab(p.clone(), CentreTab::Task(id)));
                        }
                        if let Some(m) = &w.menu {
                            let menu = match m.as_str() {
                                "model" => Some(TabMenu::Model { x: 420., y: 128. }),
                                "permission" => Some(TabMenu::Permission { x: 520., y: 128. }),
                                "session" => Some(TabMenu::SessionList { project: p.clone(), x: 14., y: 128. }),
                                "row" => Some(TabMenu::Session { project: p.clone(), id: w.session.clone().unwrap_or_default(), x: 715., y: 296. }),
                                _ => None,
                            };
                            if let Some(m) = menu {
                                pre.push(Msg::OpenMenu(m));
                            }
                        }
                        if w.rename {
                            pre.push(Msg::EditSession(w.session.clone(), Some(String::new())));
                        }
                        if let Some(s) = &w.sheet {
                            match s.as_str() {
                                "settings" => pre.push(Msg::OpenSheet(Sheet::Settings { section: SettingsSection::Models })),
                                "appearance" => pre.push(Msg::OpenSheet(Sheet::Settings { section: SettingsSection::Appearance })),
                                "gateway" => pre.push(Msg::OpenSheet(Sheet::Settings { section: SettingsSection::Gateway })),
                                "bots" => pre.push(Msg::OpenSheet(Sheet::Settings { section: SettingsSection::Bots })),
                                "add" => pre.push(Msg::OpenSheet(Sheet::AddProject { path: w.add_path.clone().unwrap_or_default(), error: None, offer: None })),
                                "end" => pre.push(Msg::OpenSheet(Sheet::ConfirmEnd { id: w.session.clone().unwrap_or_default() })),
                                _ => {}
                            }
                        }
                        if let Some(folder) = &w.add_offer {
                            pre.push(Msg::FolderExamined(crate::projectfile::next_step("project-link", "missing", std::path::Path::new(folder))));
                            pre.push(Msg::OfferCreate);
                        }
                        if w.changed_only && w.rail.is_none() {
                            pre.push(Msg::ShowRail(RailTab::Files));
                        }
                        if w.changed_only {
                            pre.push(Msg::FilesChangedOnly(true));
                        }
                        if let Some(k) = &w.knowledge {
                            pre.push(Msg::ShowRail(RailTab::Knowledge));
                            if let Some((repo, path)) = k.split_once(':') {
                                state.pending_knowledge = Some((p.clone(), repo.to_owned(), path.to_owned()));
                            }
                        }
                        if let Some(f) = w.file {
                            pre.push(Msg::ShowRail(RailTab::Files));
                            if let Some((repo, path)) = f.split_once(':') {
                                let mut dir = String::new();
                                pre.push(Msg::ToggleDir(p.clone(), repo.to_owned(), dir.clone()));
                                let parts: Vec<&str> = path.split('/').collect();
                                for part in parts.iter().take(parts.len().saturating_sub(1)) {
                                    dir = if dir.is_empty() { part.to_string() } else { format!("{dir}/{part}") };
                                    pre.push(Msg::ToggleDir(p.clone(), repo.to_owned(), dir.clone()));
                                }
                                pre.push(Msg::FilesSelect(repo.to_owned(), path.to_owned()));
                            }
                        }
                        if let Some(k) = w.close {
                            pre.push(Msg::CloseTab(p.clone(), k));
                        }
                    }
                    state.pending = pre;
                }
                let before = state.projects.len();
                let previous = state.selected_id();
                let order_before: Vec<String> = state.ordered_projects().iter().map(|p| p.id.clone()).collect();
                state.projects = ps;
                assign_colours(&mut state.cfg, &state.projects);
                let sel = match previous {
                    Some(gone) if state.project(&gone).is_none() => state.neighbour_of(&order_before, &gone).or_else(|| state.selected_id()),
                    _ => state.selected_id(),
                };
                state.selected = sel;
                if state.projects.len() != before {
                    fx.push(Effect::SaveConfig);
                }
                if let Some(sel) = state.selected_id() {
                    fx.push(Effect::LoadTasks(sel.clone()));
                    fx.push(Effect::LoadSessions(sel.clone()));
                    fx.push(Effect::LoadBots(sel.clone()));
                    if state.rail == RailTab::Knowledge {
                        fx.extend(load_knowledge_for_selected(state));
                    }
                }
                for p in state.projects.iter().filter(|p| Some(p.id.as_str()) != state.selected_id().as_deref()).map(|p| p.id.clone()) {
                    fx.push(Effect::LoadTasks(p.clone()));
                    fx.push(Effect::LoadBots(p));
                }
                if same {
                    state.unchanged = true;
                }
            }
            Err(e) => {
                if matches!(&e, ApiError::Refused { status: 404 | 405, .. }) {
                    let text = crate::strings::t("notice.projects_too_old").to_owned();
                    state.projects_error = Some(text.clone());
                    state.notice = Some(Notice { text });
                } else {
                    state.projects_error = Some(e.to_string());
                }
            }
        }
        Msg::ProjectAdded(res) => match res {
            Ok(p) => {
                if !state.projects.iter().any(|q| q.id == p.id) {
                    state.projects.push(p.clone());
                }
                assign_colours(&mut state.cfg, &state.projects);
                if !state.cfg.tab_order.contains(&p.id) {
                    state.cfg.tab_order.push(p.id.clone());
                }
                state.selected = Some(p.id.clone());
                state.set_sheet(None);
                fx.push(Effect::SaveConfig);
                fx.push(Effect::LoadTasks(p.id.clone()));
                fx.push(Effect::LoadSessions(p.id.clone()));
                fx.push(Effect::LoadBots(p.id.clone()));
            }
            Err(e) => {
                if let Some(Sheet::AddProject { path, error, offer, .. }) = state.sheet.as_mut() {
                    *offer = None;
                    match (&e, path.trim()) {
                        (ApiError::Refused { code, message, .. }, p) if !p.is_empty() && crate::projectfile::is_missing_file(code, message) => {
                            fx.push(Effect::ExamineFolder(std::path::PathBuf::from(p), code.clone(), message.clone()));
                        }
                        _ => *error = Some(add_refusal_text(&e)),
                    }
                }
            }
        }
        Msg::ProjectRemoved(project, res) => match res {
            Ok(_) => {
                let previous = state.selected_id();
                let order_before: Vec<String> = state.ordered_projects().iter().map(|p| p.id.clone()).collect();
                state.projects.retain(|p| p.id != project);
                state.cfg.tab_order.retain(|id| id != &project);
                let sel = if previous.as_deref() == Some(project.as_str()) {
                    state.neighbour_of(&order_before, &project).or_else(|| state.selected_id())
                } else {
                    state.selected_id()
                };
                state.selected = sel.clone();
                state.cfg.selected = sel.clone();
                state.set_sheet(None);
                fx.push(Effect::SaveConfig);
                if let Some(sel) = sel {
                    fx.push(Effect::LoadTasks(sel.clone()));
                    fx.push(Effect::LoadSessions(sel));
                }
            }
            Err(e) => {
                let text = plain_error(&e);
                if let Some(Sheet::RemoveProject { error, .. }) = state.sheet.as_mut() {
                    *error = Some(text);
                } else {
                    state.notice = Some(Notice { text });
                }
            }
        },
        Msg::FolderExamined(next) => {
            if let Some(Sheet::AddProject { path, error, offer, .. }) = state.sheet.as_mut() {
                match next {
                    crate::projectfile::Next::OfferCreate(folder) => {
                        *error = None;
                        *offer = Some(AddOffer { folder, confirm: false });
                    }
                    crate::projectfile::Next::NoRepository(f) => {
                        *error = Some(crate::strings::t("add.no_repository").to_owned());
                        let _ = (f, path);
                    }
                    crate::projectfile::Next::Refused(msg) => *error = Some(format!("{}: {msg}", crate::strings::t("add.refused"))),
                }
            }
        }
        Msg::OfferCreate => {
            if let Some(Sheet::AddProject { offer, .. }) = state.sheet.as_mut() {
                if let Some(o) = offer.as_mut() {
                    o.confirm = true;
                }
            }
        }
        Msg::ProjectFileWritten(res) => {
            if let Some(Sheet::AddProject { path, error, offer, .. }) = state.sheet.as_mut() {
                match res {
                    Ok(()) => {
                        *offer = None;
                        let p = path.clone();
                        fx.push(Effect::AddProject(p));
                    }
                    Err(e) => {
                        *offer = None;
                        *error = Some(format!("{}: {e}", crate::strings::t("add.refused")));
                    }
                }
            }
        }
        Msg::TasksLoaded(project, res) => match res {
            Ok(mut ts) => {
                keep_live_stamps(state.tasks.get(&project).map(|t| t.as_slice()), &mut ts);
                stamp_live(&mut ts, now_ms());
                let waiting: Vec<String> = ts.iter().filter(|t| t.outcome() == Outcome::WaitingForYou).map(|t| t.id.clone()).collect();
                let same = state.tasks.get(&project) == Some(&ts);
                state.tasks.insert(project, ts);
                for id in waiting {
                    let tt = state.task_tabs.entry(id.clone()).or_default();
                    if tt.detail.is_none() && !tt.loading {
                        tt.loading = true;
                        fx.push(Effect::LoadTask(id));
                    }
                }
                if same && fx.is_empty() {
                    state.unchanged = true;
                }
            }
            Err(_) => {}
        },
        Msg::SessionsLoaded(project, res) => match res {
            Ok(ss) => {
                let same = state.sessions.get(&project) == Some(&ss);
                let mut named = 0;
                for s in &ss {
                    if s.title.as_deref().is_none_or(str::is_empty) && !state.cfg.titles.contains_key(&s.id) {
                        name_session(state, &project, &s.id, String::new());
                        named += 1;
                    }
                }
                let stale = state.chat_key(&project).and_then(|key| {
                    let c = state.chat.get(&key).filter(|c| c.loaded)?;
                    c.session_id.clone().filter(|id| ss.iter().any(|s| &s.id == id && s.busy != c.streaming))
                });
                state.sessions.insert(project, ss);
                if named > 0 {
                    fx.push(Effect::SaveConfig);
                } else if same && stale.is_none() {
                    state.unchanged = true;
                }
                if let Some(id) = stale {
                    fx.push(Effect::LoadSession(id));
                }
            }
            Err(_) => {}
        },
        _ => {}
    }
    fx
}
