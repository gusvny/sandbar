use super::*;
use super::chat::{apply_held, held_with, trim_held, Kept};

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::EventsLoaded(res) => {
            state.polling = false;
            let mut heard = false;
            match res {
                Ok(page) => {
                    heard = !page.events.is_empty();
                    let missed = state.since > 0 && page.first > 0 && page.first > state.since + 1;
                    state.since = page.next;
                    if missed || page.events.iter().any(|e| e.kind == "project") {
                        fx.push(Effect::LoadProjects);
                    }
                    let touched: BTreeSet<String> = if missed { state.projects.iter().map(|p| p.id.clone()).collect() } else { projects_touched(state, &page.events) };
                    for e in page.events.iter().filter(|e| e.kind == "session") {
                        if e.change.get("state").and_then(Value::as_str) != Some("goal") {
                            continue;
                        }
                        let goal = e.change.get("goal").and_then(Value::as_str).map(str::to_owned);
                        set_goal_everywhere(state, &e.task, goal);
                    }
                    for e in page.events.iter().filter(|e| e.kind == "session" && e.change.get("state").and_then(Value::as_str) == Some("deleted")) {
                        forget_session(state, &e.task);
                        if state.cfg.titles.remove(&e.task).is_some() {
                            fx.push(Effect::SaveConfig);
                        }
                    }
                    let refresh_tabs: Vec<String> = if missed {
                        state.task_tabs.keys().cloned().collect()
                    } else {
                        page.events.iter().map(|e| e.task.clone()).filter(|id| state.task_tabs.contains_key(id)).collect()
                    };
                    for (id, tt) in state.task_tabs.clone() {
                        if tt.detail.as_ref().is_none_or(|d| d.task.is_open()) || refresh_tabs.contains(&id) {
                            fx.push(Effect::LoadTask(id.clone()));
                            fx.push(Effect::LoadActivities(id.clone()));
                            if let Some(d) = tt.detail.as_ref() {
                                for c in d.task.worktrees_repos() {
                                    fx.push(Effect::LoadDiff(id.clone(), c));
                                }
                            }
                        }
                    }
                    for p in touched {
                        fx.push(Effect::LoadTasks(p.clone()));
                        fx.push(Effect::LoadSessions(p.clone()));
                        fx.push(Effect::LoadBots(p.clone()));
                        if state.rail == RailTab::Knowledge || state.active_of(&p).knowledge().is_some() {
                            fx.push(Effect::LoadKnowledge(p));
                        }
                    }
                    if missed {
                        let open: Vec<String> = state.chat.values().filter_map(|c| c.session_id.clone()).collect();
                        for id in open {
                            fx.push(Effect::LoadSession(id));
                        }
                    }
                }
                Err(_) => {}
            }
            if !heard {
                state.unchanged = true;
            }
            fx.push(Effect::PollEvents(state.since));
        }
        Msg::SessionLoaded(res) => {
            let mut paste_after: Option<Msg> = None;
            match res {
            Ok(s) => {
                let mut paste_first = None;
                if let Some((p, bytes)) = state.pending_paste.take().filter(|(p, _)| *p == s.project && !s.ended && !s.busy) {
                    if let Some((media_type, ext)) = crate::attach::sniff(&bytes) {
                        paste_first = Some(Msg::PasteImage(p, crate::attach::paste_name(ext, 0), media_type, bytes));
                    }
                }
                let pending_say = state.pending_say.clone().filter(|_| !s.ended && !s.busy && paste_first.is_none());
                if pending_say.is_some() {
                    state.pending_say = None;
                }
                let pending_draft = state.pending_draft.take().filter(|_| !s.ended && !s.busy);
                let key = session_chat_key(state, &s.id);
                let same = state.chat.get(&key).is_some_and(|c| c.loaded && c.session_id.as_deref() == Some(s.id.as_str()));
                let chat = state.chat.entry(key).or_default();
                if chat.project.is_empty() {
                    chat.project = s.project.clone();
                }
                for a in s.attachments.iter().filter(|a| !a.is_sent()) {
                    chat.attachments.sent_names.entry(a.id.clone()).or_insert_with(|| (a.name.clone(), a.bytes));
                }
                chat.sent = crate::sent::files_of(&s.attachments);
                if let Some(text) = pending_draft {
                    chat.draft = text;
                }
                let incoming = s.messages.clone().unwrap_or_default();
                let before = if same { chat.newest_held() } else { 0 };
                let (history, holes, older) = match same {
                    true => held_with(chat, incoming, s.older_count),
                    false => (incoming, Vec::new(), s.older_count),
                };
                apply_held(chat, history, holes, older, if same { Kept::Unrecorded(s.older_count) } else { Kept::None });
                if !same {
                    chat.trimmed = 0;
                    chat.hole_loading.clear();
                    chat.live_watermark = chat.newest_held();
                    chat.turn_start_watermark = 0;
                    chat.tail_refresh_left = super::chat::TAIL_REFRESH_LIMIT;
                    chat.tail_refresh_pending = false;
                }
                trim_held(chat);
                chat.ended = s.ended;
                if chat.session_id.as_deref() != Some(s.id.as_str()) {
                    chat.forget_parses();
                    chat.turn_error = None;
                    chat.turn_full = false;
                }
                chat.session_id = Some(s.id.clone());
                chat.tasks_created = s.tasks_created.clone();
                if !same {
                    chat.expanded_tool_groups.clear();
                    chat.collapsed_tool_groups.clear();
                    chat.expanded_earlier_steps.clear();
                    chat.expanded_details.clear();
                }
                if !same {
                    chat.strip_folded = false;
                    chat.older_loading = false;
                }
                chat.bot_name = s.bot_name.clone();
                chat.bot_goal = s.bot_goal.clone();
                chat.model = s.model.clone();
                chat.thinking = s.thinking.clone();
                chat.permission = s.permission.clone();
                chat.models_available = s.models_available.clone().unwrap_or_default();
                chat.context = s.context;
                crate::turn::reset(&mut chat.turn);
                chat.streaming = s.busy;
                if !same {
                    reset_queue(chat);
                }
                if s.busy && !s.ended {
                    chat.turn.phase = Phase::Streaming;
                    chat.turn.attached = false;
                }
                let running = s.busy && !s.ended;
                queue_take_view(chat, crate::api::QueueView { queue: s.queue.clone(), revision: s.queue_revision }, true);
                reconcile_queue(chat, s.messages.as_deref(), before, running);
                if running {
                    fx.extend(queue_maybe_pump(chat, &s.project));
                }
                chat.streaming = s.busy;
                chat.loaded = true;
                if !running {
                    chat.stream_opened = false;
                    chat.stream_dropped = false;
                }
                if let Some(text) = pending_say {
                    chat.items.push(person_message(chat.newest_held(), text.clone(), Vec::new(), false, Some(Delivery::Sending)));
                    fx.push(Effect::StreamMessage(s.id.clone(), s.project.clone(), text, Vec::new()));
                }
                if let Some(m) = paste_first {
                    paste_after = Some(m);
                }
                chat.hint = if s.ended { Some(crate::strings::t("chat.ended").to_owned()) } else if s.busy { Some(crate::strings::t("chat.busy_hint").to_owned()) } else { None };
                chat.tail_refresh_pending = !running && !s.ended && chat.tail_refresh_left > 0 && super::chat::live_assistant_unrecorded(chat);
                if chat.tail_refresh_pending && chat.tail_refresh_left == super::chat::TAIL_REFRESH_LIMIT {
                    chat.tail_refresh_left -= 1;
                    fx.push(Effect::LoadSession(s.id.clone()));
                }
                if s.kind() == crate::sidebar::Kind::Bot {
                    fx.push(Effect::LoadSubscriptions(s.id.clone()));
                }
            }
            Err(e) => {
                if let Some(sel) = state.selected_id() {
                    state.chat_mut(&sel).hint = Some(e.to_string());
                }
            }
        }
            if let Some(m) = paste_after {
                fx.extend(reduce(state, m));
            }
        }
        Msg::LoadOlderChat(project) => {
            let chat = state.chat_mut(&project);
            if chat.older_loading || chat.older_count == 0 {
                return fx;
            }
            let Some(before) = chat.history.first().map(|m| m.id) else { return fx };
            let Some(session) = chat.session_id.clone() else { return fx };
            chat.older_loading = true;
            fx.push(Effect::LoadSessionPage(session, before));
        }
        Msg::SessionPageLoaded(id, res) => {
            let key = session_chat_key(state, &id);
            let Some(chat) = state.chat.get_mut(&key) else { return fx };
            chat.older_loading = false;
            match res {
                Ok(page) => {
                    let arrived = page.messages.clone().unwrap_or_default();
                    if arrived.is_empty() {
                        return fx;
                    }
                    let (history, holes, older) = held_with(chat, arrived.clone(), page.older_count);
                    apply_held(chat, history, holes, older, Kept::Arrived(arrived));
                    chat.trimmed = 0;
                    trim_held(chat);
                }
                Err(e) => {
                    chat.hint = Some(e.message());
                }
            }
        }
        Msg::LoadGap(project, before) => {
            let chat = state.chat_mut(&project);
            if chat.hole_loading.contains(&before) {
                return fx;
            }
            let known = chat.holes.iter().any(|hole| chat.history.get(hole.at).map(|m| m.id) == Some(before));
            let Some(session) = chat.session_id.clone() else { return fx };
            if !known {
                return fx;
            }
            chat.hole_loading.insert(before);
            fx.push(Effect::LoadSessionGap(session, before));
        }
        Msg::GapPageLoaded(id, before, res) => {
            let key = session_chat_key(state, &id);
            let Some(chat) = state.chat.get_mut(&key) else { return fx };
            chat.hole_loading.remove(&before);
            match res {
                Ok(page) => {
                    let arrived = page.messages.clone().unwrap_or_default();
                    if arrived.is_empty() {
                        return fx;
                    }
                    let (history, holes, older) = held_with(chat, arrived.clone(), page.older_count);
                    apply_held(chat, history, holes, older, Kept::Arrived(arrived));
                    trim_held(chat);
                }
                Err(e) => {
                    chat.hint = Some(e.message());
                }
            }
        }
        Msg::SubscriptionsLoaded(id, res) => {
            let Ok(subs) = res else { return fx };
            let key = session_chat_key(state, &id);
            let Some(chat) = state.chat.get_mut(&key) else { return fx };
            let before = chat.subscriptions.take();
            let fired = subs.iter().any(|s| {
                s.last_fired_at.is_some() && !before.as_deref().unwrap_or(&[]).iter().any(|old| old.id == s.id && old.last_fired_at == s.last_fired_at)
            });
            let same = before.as_deref() == Some(subs.as_slice());
            chat.subscriptions = Some(subs);
            if same {
                state.unchanged = true;
                return fx;
            }
            if fired && chat.loaded && !chat.streaming {
                fx.push(Effect::LoadSession(id));
            }
        }
        Msg::SessionCreated(res) => match res {
            Ok(s) => {
                let project = s.project.clone();
                state.open_chat(&project, &s.id);
                let chat = state.chat_session_mut(&s.id);
                chat.items.clear();
                chat.history = std::rc::Rc::new(Vec::new());
                chat.older_count = 0;
                chat.older_loading = false;
                chat.holes.clear();
                chat.hole_loading.clear();
                chat.trimmed = 0;
                chat.ended = false;
                chat.streaming = false;
                chat.hint = None;
                chat.turn_error = None;
                chat.turn_full = false;
                chat.draft.clear();
                chat.reader = None;
                chat.loaded = false;
                crate::turn::reset(&mut chat.turn);
                chat.forget_parses();
                reset_queue(chat);
                chat.session_id = Some(s.id.clone());
                chat.tasks_created = None;
                chat.notices.clear();
                chat.bot_name = s.bot_name.clone();
                chat.bot_goal = s.bot_goal.clone();
                chat.model = s.model.clone();
                chat.thinking = s.thinking.clone();
                chat.permission = s.permission.clone();
                chat.models_available = s.models_available.clone().unwrap_or_default();
                chat.context = s.context;
                if s.title.as_deref().is_none_or(str::is_empty) {
                    state.sessions.entry(project.clone()).or_default().insert(0, s.clone());
                    name_session(state, &project, &s.id, String::new());
                    fx.push(Effect::SaveConfig);
                } else {
                    state.sessions.entry(project.clone()).or_default().insert(0, s.clone());
                }
                fx.push(Effect::LoadSession(s.id.clone()));
            }
            Err(e) => {
                if let Some(sel) = state.selected_id() {
                    state.chat_mut(&sel).hint = Some(e.to_string());
                }
            }
        }
        Msg::BotCreated(res) => match res {
            Ok(b) => {
                state.set_sheet(None);
                let project = b.project.clone();
                state.bots.entry(project.clone()).or_default().retain(|x| x.id != b.id);
                state.bots.entry(project.clone()).or_default().insert(0, b.clone());
                let session = Session {
                    id: b.id.clone(),
                    project: project.clone(),
                    role: b.role.clone(),
                    title: Some(b.name.clone()),
                    kind: Some("bot".into()),
                    model: Some(b.model.clone()).filter(|m| !m.is_empty()),
                    bot_name: Some(b.name.clone()),
                    bot_goal: b.goal.clone(),
                    created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    ..Default::default()
                };
                state.sessions.entry(project.clone()).or_default().insert(0, session);
                state.open_chat(&project, &b.id);
                let chat = state.chat_session_mut(&b.id);
                chat.items.clear();
                chat.history = std::rc::Rc::new(Vec::new());
                chat.older_count = 0;
                chat.older_loading = false;
                chat.holes.clear();
                chat.hole_loading.clear();
                chat.trimmed = 0;
                chat.ended = false;
                chat.streaming = false;
                chat.hint = None;
                chat.turn_error = None;
                chat.turn_full = false;
                chat.draft.clear();
                chat.reader = None;
                chat.loaded = false;
                chat.tasks_created = None;
                chat.notices.clear();
                chat.expanded_tool_groups.clear();
                chat.collapsed_tool_groups.clear();
                chat.expanded_earlier_steps.clear();
                chat.expanded_details.clear();
                chat.strip_folded = false;
                chat.bot_name = Some(b.name.clone());
                chat.bot_goal = b.goal.clone();
                chat.model = Some(b.model.clone()).filter(|m| !m.is_empty());
                crate::turn::reset(&mut chat.turn);
                reset_queue(chat);
                chat.session_id = Some(b.id.clone());
                state.open_tab(&project, CentreTab::Chat);
                fx.push(Effect::LoadSession(b.id.clone()));
                fx.push(Effect::LoadSessions(project.clone()));
                fx.push(Effect::LoadBots(project));
            }
            Err(e) => {
                if let Some(Sheet::NewBot { error, .. }) = state.sheet.as_mut() {
                    *error = Some(plain_error(&e));
                } else {
                    state.notice = Some(Notice { text: plain_error(&e) });
                }
            }
        },
        Msg::OpenNewBot(project) => {
            let Some(p) = state.project(&project).cloned() else { return fx };
            let role = p.bot_role();
            let model = role_model(&p, &role).or_else(|| state.models.first().map(|m| m.id.clone())).unwrap_or_default();
            let name = crate::names::pick(&used_bot_names(state, &project)).to_owned();
            state.set_sheet(Some(Sheet::NewBot { project, role, model, goal: String::new(), name, error: None }));
            state.menu = None;
        }
        Msg::BotRole(role) => {
            if let Some(Sheet::NewBot { role: r, .. }) = state.sheet.as_mut() {
                *r = role;
            }
        }
        Msg::BotModel(model) => {
            if let Some(Sheet::NewBot { model: m, .. }) = state.sheet.as_mut() {
                *m = model;
            }
        }
        Msg::AssignTask(id, owner) => {
            let task = state.task(&id);
            let Some(_) = task else { return fx };
            let tt = state.task_tabs.entry(id.clone()).or_default();
            if tt.assigning {
                return fx;
            }
            tt.assigning = true;
            tt.error = None;
            state.menu = None;
            fx.push(Effect::SetTaskOwner(id, owner));
        }
        Msg::OwnerSet(id, res) => {
            let tt = state.task_tabs.entry(id.clone()).or_default();
            tt.assigning = false;
            match *res {
                Ok(d) => {
                    tt.detail = Some(d.clone());
                    tt.error = None;
                    if let Some(ts) = state.tasks.get_mut(&d.task.project) {
                        match ts.iter_mut().find(|t| t.id == d.task.id) {
                            Some(t) => {
                                t.owner = d.task.owner.clone();
                                if !d.task.state.is_empty() {
                                    t.state = d.task.state.clone();
                                }
                            }
                            None => ts.insert(0, d.task.clone()),
                        }
                    }
                    fx.push(Effect::LoadActivities(id.clone()));
                    fx.push(Effect::LoadTasks(d.task.project.clone()));
                }
                Err(e) => {
                    let missing = match &e {
                        ApiError::Refused { status: 405, .. } => true,
                        ApiError::Refused { status: 404, code, .. } => code != "task-not-found",
                        _ => false,
                    };
                    if missing {
                        state.owner_change = Some(false);
                        tt.error = Some(crate::strings::t("bot.owner_unsupported").to_owned());
                    } else {
                        tt.error = Some(plain_error(&e));
                    }
                }
            }
        }
        Msg::PickSession(project, id) => {
            state.open_chat(&project, &id);
            let chat = state.chat_session_mut(&id);
            chat.hint = None;
            chat.turn_error = None;
            chat.turn_full = false;
            chat.editing = None;
            chat.rename_error = None;
            crate::turn::reset(&mut chat.turn);
            chat.streaming = false;
            fx.push(Effect::LoadSession(id));
        }
        Msg::ReopenSession(id) => {
            if state.reopening.insert(id.clone()) {
                fx.push(Effect::ReopenSession(id));
            }
        }
        Msg::SessionReopened(id, res) => {
            state.reopening.remove(&id);
            let open = state.chat.contains_key(&id) || state.chat.values().any(|c| c.session_id.as_deref() == Some(id.as_str()));
            let project = if open { chat_project(state, &session_chat_key(state, &id)) } else { project_of_session(state, &id) };
            match res {
                Ok(new) => {
                    if open {
                        let key = session_chat_key(state, &id);
                        let c = state.chat.get_mut(&key).expect("a chat that was just found");
                        c.ended = true;
                        c.streaming = false;
                        crate::turn::reset(&mut c.turn);
                        reset_queue(c);
                        c.hint = Some(crate::strings::t("chat.reopened").to_owned());
                    }
                    let project = if project.is_empty() { new.project.clone() } else { project };
                    state.sessions.entry(project.clone()).or_default().insert(0, new.clone());
                    state.open_chat(&project, &new.id);
                    fx.push(Effect::LoadSession(new.id.clone()));
                    fx.push(Effect::LoadSessions(project.clone()));
                    fx.push(Effect::LoadBots(project.clone()));
                    fx.push(Effect::LoadSubscriptions(new.id.clone()));
                }
                Err(e) => state.notice = Some(Notice { text: plain_error(&e) }),
            }
        }
        Msg::NewSession(project, role) => fx.push(Effect::CreateSession(project, role)),
        Msg::EndSession(id) => fx.push(Effect::EndSession(id)),
        Msg::DeleteSession(id) => fx.push(Effect::DeleteSession(id)),
        Msg::SessionDeleted(id, res) => match res {
            Ok(_) => {
                for p in forget_session(state, &id) {
                    fx.push(Effect::LoadSessions(p.clone()));
                    fx.push(Effect::LoadBots(p));
                }
                if state.cfg.titles.remove(&id).is_some() {
                    fx.push(Effect::SaveConfig);
                }
            }
            Err(e) => state.notice = Some(Notice { text: plain_error(&e) }),
        },
        Msg::SessionEnded(id, res) => {
            let open = state.chat.contains_key(&id) || state.chat.values().any(|c| c.session_id.as_deref() == Some(id.as_str()));
            let project = if open { chat_project(state, &session_chat_key(state, &id)) } else { project_of_session(state, &id) };
            if open {
                let key = session_chat_key(state, &id);
                let c = state.chat.get_mut(&key).expect("a chat that was just found");
                c.ended = true;
                c.streaming = false;
                crate::turn::reset(&mut c.turn);
                reset_queue(c);
                c.hint = Some(match res {
                    Ok(_) => crate::strings::t("chat.ended").to_owned(),
                    Err(e) => e.to_string(),
                });
            }
            if !project.is_empty() {
                fx.push(Effect::LoadSessions(project));
            }
        }
        Msg::ClearGoal(project, id) => {
            let bot = state.sessions.get(&project).and_then(|ss| ss.iter().find(|s| s.id == id)).and_then(crate::bot::goal_to_clear).map(|(name, _)| name.to_owned());
            if let Some(name) = bot {
                fx.push(Effect::ClearGoal(project, name));
            }
        }
        Msg::GoalCleared(res) => match res {
            Ok(answer) => set_goal_everywhere(state, &answer.session, answer.goal.clone()),
            Err(e) => state.notice = Some(Notice { text: plain_error(&e) }),
        },
        Msg::SetBotDelivery(project, name, mode) => {
            fx.push(Effect::SetBotDelivery(project, name, mode));
        }
        Msg::BotDeliverySaved(project, name, _mode, res) => match res {
            Ok(saved) => {
                if let Some(list) = state.bots.get_mut(&project) {
                    for b in list.iter_mut().filter(|b| b.name == name) {
                        b.delivery_mode = Some(saved.clone());
                    }
                }
            }
            Err(e) => {
                state.notice = Some(Notice { text: plain_error(&e) });
            }
        },
        _ => {}
    }
    fx
}

fn set_goal_everywhere(state: &mut AppState, session: &str, goal: Option<String>) {
    for ss in state.sessions.values_mut() {
        for s in ss.iter_mut().filter(|s| s.id == session) {
            s.bot_goal = goal.clone();
        }
    }
    for c in state.chat.values_mut().filter(|c| c.session_id.as_deref() == Some(session)) {
        c.bot_goal = goal.clone();
    }
    for b in state.bots.values_mut().flatten().filter(|b| b.id == session) {
        b.goal = goal.clone();
    }
}

fn forget_session(state: &mut AppState, id: &str) -> BTreeSet<String> {
    let mut projects = BTreeSet::new();
    for (project, ss) in state.sessions.iter_mut() {
        if ss.iter().any(|s| s.id == id) {
            ss.retain(|s| s.id != id);
            projects.insert(project.clone());
        }
    }
    let opened: Vec<String> = state.chat_open.iter().filter(|(_, open)| open.as_str() == id).map(|(project, _)| project.clone()).collect();
    for project in opened {
        state.chat_open.remove(&project);
        projects.insert(project);
    }
    let chats: Vec<(String, String)> = state.chat.iter().filter(|(key, c)| key.as_str() == id || c.session_id.as_deref() == Some(id)).map(|(key, c)| (key.clone(), c.project.clone())).collect();
    for (key, project) in chats {
        state.chat.remove(&key);
        if !project.is_empty() {
            projects.insert(project);
        }
    }
    for (project, bs) in state.bots.iter_mut() {
        if bs.iter().any(|b| b.id == id) {
            bs.retain(|b| b.id != id);
            projects.insert(project.clone());
        }
    }
    projects
}
