use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::SelectProject(id) => {
            if state.project(&id).is_some() {
                state.selected = Some(id.clone());
                state.cfg.selected = Some(id.clone());
                state.menu = None;
                fx.push(Effect::LoadTasks(id.clone()));
                fx.push(Effect::LoadSessions(id.clone()));
                fx.push(Effect::LoadBots(id.clone()));
                if state.rail == RailTab::Knowledge {
                    fx.extend(load_knowledge_for_selected(state));
                }
                fx.push(Effect::SaveConfig);
            }
        }
        Msg::ReorderTab { from, to } => {
            let mut order: Vec<String> = state.ordered_projects().iter().map(|p| p.id.clone()).collect();
            if let (Some(a), Some(b)) = (order.iter().position(|x| *x == from), order.iter().position(|x| *x == to)) {
                order.remove(a);
                order.insert(b, from.clone());
                state.cfg.tab_order = order;
                fx.push(Effect::SaveConfig);
            }
        }
        Msg::OpenTab(project, tab) => {
            if let CentreTab::File { repo, path } = &tab {
                if let Some(target) = crate::viewer::Target::of(path).filter(|t| t.kind != crate::viewer::Kind::Markdown).and_then(|_| state.repo_file(&project, repo, path)) {
                    return apply_viewer::apply(state, Msg::OpenViewer { project, path: target });
                }
            }
            state.open_tab(&project, tab.clone());
            match &tab {
                CentreTab::Task(id) => {
                    fx.push(Effect::LoadTask(id.clone()));
                    fx.push(Effect::LoadActivities(id.clone()));
                }
                CentreTab::File { repo, path } => {
                    if !state.files.tabs.contains_key(&tab.key()) {
                        state.files.tabs.insert(tab.key(), FileTab { content: Err(String::new()), loading: true });
                        fx.push(Effect::LoadFile(project, repo.clone(), path.clone()));
                    }
                }
                CentreTab::Knowledge { repo, path, .. } => {
                    if !state.knowledge.tabs.contains_key(&tab.key()) {
                        state.knowledge.tabs.insert(tab.key(), FileTab { content: Err(String::new()), loading: true });
                        fx.push(Effect::LoadKnowledgeBody(project, tab.key(), repo.clone(), path.clone()));
                    }
                }
                CentreTab::Chat | CentreTab::Viewer { .. } => {}
            }
        }
        Msg::CloseTab(project, key) => {
            state.close_tab(&project, &key);
            if let Some(id) = key.strip_prefix("task:") {
                if !state.tabs.values().flatten().any(|t| matches!(t, CentreTab::Task(x) if x == id)) {
                    state.task_tabs.remove(id);
                }
            }
            if let Some(p) = key.strip_prefix("viewer:") {
                if !state.tabs.values().flatten().any(|t| t.key() == key) {
                    state.viewer.forget(p);
                }
            }
            if let Some(k) = key.strip_prefix("file:") {
                if !state.tabs.values().flatten().any(|t| t.key() == key) {
                    state.files.tabs.remove(k);
                }
            }
            if key.starts_with("know:") && !state.tabs.values().flatten().any(|t| t.key() == key) {
                state.knowledge.tabs.remove(&key);
            }
        }
        Msg::CloseActiveTab => {
            if let Some(p) = state.selected_id() {
                let tabs = state.tabs_of(&p);
                let i = state.active_tab.get(&p).copied().unwrap_or(0).min(tabs.len().saturating_sub(1));
                let active = tabs.get(i).cloned().unwrap_or(CentreTab::Chat);
                if !matches!(active, CentreTab::Chat) {
                    let back = matches!(active, CentreTab::Knowledge { .. }) && i > 0;
                    fx.extend(reduce(state, Msg::CloseTab(p.clone(), active.key())));
                    if back {
                        state.active_tab.insert(p, i - 1);
                    }
                }
            }
        }
        Msg::ShowRail(r) => {
            state.rail = r;
            if state.rail == RailTab::Files {
                fx.extend(load_files_for_selected(state));
            }
            if state.rail == RailTab::Knowledge {
                fx.extend(load_knowledge_for_selected(state));
            }
        }
        Msg::ToggleGroup(g) => state.rail_collapsed.toggle(g),
        Msg::ToggleBotBlock => {
            state.cfg.bot_block_open = !state.cfg.bot_block_open;
            fx.push(Effect::SaveConfig);
        }
        Msg::ShowMoreDone => state.rail_done_all = true,
        Msg::RailKey(k) => fx.extend(rail_key(state, k)),
        Msg::RailSelect(id) => state.rail_selected = id,
        Msg::RailResize(w, window_w) => state.rail_live = Some(railgrip::clamp_rail_width(w, window_w)),
        Msg::RailDragEnd => {
            if let Some(w) = state.rail_live.take() {
                if railgrip::should_save(state.cfg.rail_width, w) {
                    state.cfg.rail_width = w;
                    fx.push(Effect::SaveConfig);
                }
            }
        }
        Msg::RailReset => {
            state.rail_live = None;
            state.cfg.rail_width = railgrip::DEFAULT_RAIL_WIDTH;
            fx.push(Effect::SaveConfig);
        }
        Msg::SidebarResize(w, window_w) => state.sidebar_live = Some(crate::sidebar::clamp_width(w, window_w)),
        Msg::SidebarDragEnd => {
            if let Some(w) = state.sidebar_live.take() {
                if crate::sidebar::should_save(state.cfg.sidebar_width, w) {
                    state.cfg.sidebar_width = w;
                    fx.push(Effect::SaveConfig);
                }
            }
        }
        Msg::SidebarReset => {
            state.sidebar_live = None;
            state.cfg.sidebar_width = crate::sidebar::DEFAULT_WIDTH;
            fx.push(Effect::SaveConfig);
        }
        Msg::SidebarKey(k) => fx.extend(sidebar_key(state, k)),
        Msg::SidebarSelect(id) => state.sidebar_selected = id,
        _ => {}
    }
    fx
}
