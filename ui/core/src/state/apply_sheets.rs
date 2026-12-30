use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::OpenSheet(sheet) => {
            state.set_sheet(Some(sheet));
            state.menu = None;
            fx.extend(apply_gateway::ask_when_open(state));
        }
        Msg::OpenPicture(source) => {
            fx.extend(picture_effects(state, &source));
            state.set_sheet(Some(Sheet::Picture { source, error: None }));
            state.menu = None;
        }
        Msg::PictureRead(session, id, res) => {
            if let Err(e) = res {
                if let Some(Sheet::Picture { source: PictureSource::Attachment { chat, id: open, .. }, error }) = state.sheet.as_mut() {
                    if chat == &session && open == &id {
                        *error = Some(e.message().to_owned());
                    }
                }
            }
        }
        Msg::FilePictureRead(project, repo, path, res) => {
            if let Err(e) = res {
                if let Some(Sheet::Picture { source: PictureSource::File { project: p, repo: r, path: open, .. }, error }) = state.sheet.as_mut() {
                    if p == &project && r == &repo && open == &path {
                        *error = Some(e.message().to_owned());
                    }
                }
            }
        }
        Msg::SheetUpdate(sheet) => state.set_sheet(Some(sheet)),
        Msg::SheetTyped(which, text) => {
            if let Some(Sheet::NewBot { goal, name, .. }) = state.sheet.as_mut() {
                if which == 0 {
                    *goal = text;
                } else {
                    *name = text;
                }
            }
        }
        Msg::ToggleRemoveForce => {
            if let Some(Sheet::RemoveProject { force, .. }) = state.sheet.as_mut() {
                *force = !*force;
            }
        }
        Msg::SheetSubmit => match state.sheet.clone() {
            Some(Sheet::AddProject { path, offer, .. }) => {
                let path = path.trim().to_owned();
                if path.is_empty() {
                    return fx;
                }
                match offer.filter(|o| o.confirm) {
                    Some(o) => fx.push(Effect::WriteProjectFile(o.folder.path.clone())),
                    None => fx.push(Effect::AddProject(path)),
                }
            }
            Some(Sheet::NewTask { title, desc, workflow, .. }) => {
                if title.trim().is_empty() {
                    return fx;
                }
                if desc.trim().is_empty() {
                    if let Some(Sheet::NewTask { error, .. }) = state.sheet.as_mut() {
                        *error = Some(crate::strings::t("task.new_desc_needed").to_owned());
                    }
                    return fx;
                }
                let wf = workflow.filter(|w| !w.is_empty());
                if let Some(p) = state.selected_id() {
                    fx.push(Effect::NewTask(p, title.trim().to_owned(), desc.trim().to_owned(), wf));
                }
            }
            Some(Sheet::NewBot { project, role, model, goal, name, .. }) => {
                if let Some(problem) = crate::bot::name_problem(&name) {
                    if let Some(Sheet::NewBot { error, .. }) = state.sheet.as_mut() {
                        *error = Some(crate::strings::t(problem.words()).to_owned());
                    }
                    return fx;
                }
                if role.trim().is_empty() {
                    if let Some(Sheet::NewBot { error, .. }) = state.sheet.as_mut() {
                        *error = Some(crate::strings::t("bot.role_needed").to_owned());
                    }
                    return fx;
                }
                fx.push(Effect::CreateBot(project, role, name.trim().to_owned(), goal.trim().to_owned(), model));
            }
            Some(Sheet::Land { title, desc, .. }) => {
                if title.trim().is_empty() {
                    return fx;
                }
                if let Some(p) = state.selected_id() {
                    fx.push(Effect::NewTask(p, title.trim().to_owned(), desc.trim().to_owned(), Some("land-only".into())));
                }
            }
            Some(Sheet::Reject { task, reason, .. }) => fx.extend(reduce(state, Msg::Reject(task, reason))),
            Some(Sheet::ConfirmEnd { id }) => {
                state.set_sheet(None);
                fx.push(Effect::EndSession(id));
            }
            Some(Sheet::ConfirmDelete { id }) => {
                state.set_sheet(None);
                fx.push(Effect::DeleteSession(id));
            }
            Some(Sheet::ConfirmFullAccess { id }) => {
                state.set_sheet(None);
                state.full_access_confirmed.insert(id.clone());
                fx.push(Effect::SetPermission(id, crate::permission::FULL_ACCESS.to_owned()));
            }
            Some(Sheet::RemoveProject { project, force, .. }) => {
                if let Some(Sheet::RemoveProject { error, .. }) = state.sheet.as_mut() {
                    *error = None;
                }
                fx.push(Effect::RemoveProject(project, force));
            }
            Some(Sheet::Settings { .. }) => state.set_sheet(None),
            Some(Sheet::ConfirmQuit) => {
                state.set_sheet(None);
                state.quit = Quit::Go;
            }
            Some(Sheet::Picture { .. }) => state.set_sheet(None),
            None => {}
        },
        Msg::CloseSheet => {
            state.set_sheet(None);
            crate::quit::dismissed(state);
        }
        Msg::QuitRequested => {
            if state.quit == Quit::Go || (state.quit == Quit::Asking && state.sheet == Some(Sheet::ConfirmQuit)) {
                return fx;
            }
            if crate::quit::line(state).is_empty() {
                state.quit = Quit::Go;
            } else {
                state.quit = Quit::Asking;
                state.set_sheet(Some(Sheet::ConfirmQuit));
            }
        }
        Msg::Escape => {
            if state.sheet.take().is_some() || state.menu.take().is_some() {
                crate::quit::dismissed(state);
                return fx;
            }
            if let Some(p) = state.selected_id() {
                if state.chat(&p).queue_edit.is_some() {
                    fx.extend(reduce(state, Msg::QueueCancelEdit(p)));
                    return fx;
                }
            }
            if let Some(p) = state.selected_id() {
                if matches!(state.active_of(&p), CentreTab::Chat) && state.chat(&p).turn.phase == Phase::Streaming {
                    fx.extend(reduce(state, Msg::StopTurn(p)));
                }
            }
        }
        Msg::OpenMenu(m) => state.menu = Some(m),
        Msg::CloseMenu => state.menu = None,
        Msg::EditSession(Some(id), text) => {
            let c = session_chat_mut(state, &id);
            c.editing = Some((id, text.unwrap_or_default()));
            c.rename_error = None;
        }
        Msg::EditSession(None, _) => {
            for c in state.chat.values_mut() {
                c.editing = None;
                c.rename_error = None;
            }
        }
        Msg::RenameSession(id, title) => {
            let title = title.trim().to_owned();
            if title.is_empty() {
                state.notice = Some(Notice { text: crate::strings::t("session.name_needed").to_owned() });
                return fx;
            }
            let project = state.sessions.iter().find(|(_, ss)| ss.iter().any(|s| s.id == id)).map(|(p, _)| p.clone()).unwrap_or_default();
            let ended = state.sessions.get(&project).is_some_and(|ss| ss.iter().any(|s| s.id == id && s.ended)) || state.chat.values().any(|c| c.session_id.as_deref() == Some(id.as_str()) && c.ended);
            if ended {
                if let Some(chat) = state.chat.values_mut().find(|c| c.editing.as_ref().is_some_and(|(e, _)| *e == id)) {
                    chat.editing = None;
                    chat.rename_error = None;
                }
                state.notice = Some(Notice { text: crate::strings::t("session.ended_rename").to_owned() });
                return fx;
            }
            name_session(state, &project, &id, title.clone());
            if let Some(s) = state.sessions.get_mut(&project).and_then(|ss| ss.iter_mut().find(|s| s.id == id)) {
                let prev = s.title.clone().unwrap_or_default();
                s.title = Some(title.clone());
                if let Some(c) = state.chat.values_mut().find(|c| c.session_id.as_deref() == Some(id.as_str())) {
                    c.rename_prev = Some((id.clone(), prev));
                }
            }
            if let Some(chat) = state.chat.values_mut().find(|c| c.editing.as_ref().is_some_and(|(e, _)| *e == id)) {
                chat.editing = None;
                chat.rename_error = None;
            }
            fx.push(Effect::SaveConfig);
            fx.push(Effect::RenameSession(id, title));
        }
        Msg::SessionRenamed(id, res) => match res {
            Ok(v) => {
                if let Some(title) = v.get("title").and_then(Value::as_str) {
                    let project = state.sessions.iter().find(|(_, ss)| ss.iter().any(|s| s.id == id)).map(|(p, _)| p.clone()).unwrap_or_default();
                    name_session(state, &project, &id, title.to_owned());
                    fx.push(Effect::SaveConfig);
                }
            }
            Err(ApiError::Refused { status: 404 | 405, .. }) => {}
            Err(ApiError::Refused { code, .. }) if code == "session-ended" => {
                state.cfg.titles.remove(&id);
                fx.push(Effect::SaveConfig);
                if let Some(chat) = state.chat.values_mut().find(|c| c.editing.as_ref().is_some_and(|(e, _)| *e == id)) {
                    chat.editing = None;
                    chat.rename_error = None;
                }
                state.notice = Some(Notice { text: crate::strings::t("session.ended_refusal").to_owned() });
                let project = state.sessions.iter().find(|(_, ss)| ss.iter().any(|s| s.id == id)).map(|(p, _)| p.clone()).unwrap_or_default();
                fx.push(Effect::LoadSessions(project));
            }
            Err(ApiError::Refused { code, message, .. }) if code == "session-title-taken" => {
                let refused = state.cfg.titles.get(&id).cloned().unwrap_or_default();
                let project = state.sessions.iter().find(|(_, ss)| ss.iter().any(|s| s.id == id)).map(|(p, _)| p.clone()).unwrap_or_default();
                let prev = state.chat.values().find_map(|c| c.rename_prev.clone().filter(|(i, _)| *i == id)).map(|(_, t)| t).filter(|t| !t.is_empty());
                if let Some(t) = prev {
                    if let Some(s) = state.sessions.get_mut(&project).and_then(|ss| ss.iter_mut().find(|s| s.id == id)) {
                        s.title = Some(t.clone());
                    }
                    state.cfg.titles.insert(id.clone(), t);
                    fx.push(Effect::SaveConfig);
                }
                let key = session_chat_key(state, &id);
                if let Some(c) = state.chat.get_mut(&key) {
                    c.editing = Some((id.clone(), refused));
                    c.rename_error = Some((id.clone(), message.clone()));
                    c.rename_prev = None;
                }
                fx.push(Effect::LoadSessions(project));
            }
            Err(e) => {
                let text = plain_error(&e);
                if let Some(c) = state.chat.values_mut().find(|c| c.session_id.as_deref() == Some(id.as_str())) {
                    c.turn_error = Some(text);
                    c.turn_full = false;
                } else {
                    state.notice = Some(Notice { text });
                }
            }
        },
        Msg::DismissNotice => state.notice = None,
        Msg::LandFromChat(project) => {
            let chat = state.chat(&project);
            let title = chat.items.last().map(|i| match i {
                ChatItem::User { text, .. } => model_first_line(text),
                ChatItem::Reminder { source, .. } => model_first_line(&reminder_subject(source)),
                ChatItem::Assistant { parts, .. } => model_first_line(&assistant_text(parts)),
                ChatItem::Gap { .. } => String::new(),
            }).filter(|s| !s.is_empty()).unwrap_or_default();
            state.set_sheet(Some(Sheet::Land { title, desc: String::new(), error: None }));
        }
        _ => {}
    }
    fx
}
