use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::KnowledgeLoaded(project, res) => match res {
            Ok(listing) => {
                let same = state.knowledge.errors.get(&project).is_none()
                    && state.knowledge.entries.get(&project) == Some(&listing.entries)
                    && state.knowledge.roots.get(&project) == Some(&listing.roots)
                    && state.pending_knowledge.as_ref().is_none_or(|(p, _, _)| *p != project);
                state.knowledge.errors.remove(&project);
                if let Some((p, repo, path)) = state.pending_knowledge.take().filter(|(p, _, _)| *p == project) {
                    let title = listing.entries.iter().find(|e| e.repo == repo && e.path == path).map(crate::knowledge::row_title).map(str::to_owned).unwrap_or_default();
                    fx.extend(reduce(state, Msg::OpenTab(p, CentreTab::Knowledge { repo, path, title })));
                }
                state.knowledge.entries.insert(project.clone(), listing.entries);
                state.knowledge.roots.insert(project.clone(), listing.roots);
                fx.extend(load_knowledge_bodies(state, &project));
                fx.extend(load_knowledge_dirs(state, &project));
                if same {
                    state.unchanged = true;
                }
            }
            Err(e) => {
                state.knowledge.errors.insert(project, e.to_string());
            }
        },
        Msg::KnowledgeBodyLoaded(key, res) => {
            if state.knowledge.tabs.contains_key(&key) {
                state.knowledge.tabs.insert(key, FileTab { content: res.map_err(|e| e.to_string()), loading: false });
            }
        }
        Msg::KnowledgeFilter(f) => {
            state.knowledge.filter = f;
            let visible = state.knowledge_visible(&state.selected_id().unwrap_or_default());
            if state.knowledge.selected.as_ref().is_some_and(|id| !visible.contains(id)) {
                state.knowledge.selected = None;
            }
        }
        Msg::KnowledgeText(text) => state.knowledge.draft = text,
        Msg::KnowledgeTextSettled(text) => {
            if state.knowledge.draft == text {
                state.knowledge.text = text;
                let project = state.selected_id().unwrap_or_default();
                let visible = state.knowledge_visible(&project);
                if state.knowledge.selected.as_ref().is_some_and(|id| !visible.contains(id)) {
                    state.knowledge.selected = None;
                }
                fx.extend(load_knowledge_bodies(state, &project));
            }
        }
        Msg::KnowledgeSearchBodyLoaded(project, key, res) => {
            let body = res.map(|t| crate::knowledge::body(&t).to_lowercase()).unwrap_or_default();
            state.knowledge.bodies.entry(project).or_default().insert(key, body);
        }
        Msg::KnowledgeToggleDir(repo, path) => {
            let project = state.selected_id().unwrap_or_default();
            let history = state.knowledge_history(&project);
            let is_history = history.as_ref().is_some_and(|(hrepo, hpath)| *hrepo == repo && *hpath == path);
            if is_history {
                let folded = !state.knowledge.history_folded(&project);
                state.knowledge.history_folded.insert(project.clone(), folded);
            }
            let unfolded = !state.knowledge.history_folded(&project);
            let f = state.knowledge.folders_mut(&project, &repo);
            if !is_history && !f.open.remove(&path) {
                f.open.insert(path.clone());
            }
            let open = if is_history { unfolded } else { f.open.contains(&path) };
            if open && !f.listings.contains_key(&path) {
                fx.push(Effect::ListKnowledgeDir(project, repo, path));
            }
            let visible = state.knowledge_visible(&state.selected_id().unwrap_or_default());
            if state.knowledge.selected.as_ref().is_some_and(|id| !visible.contains(id)) {
                state.knowledge.selected = None;
            }
        }
        Msg::KnowledgeDirListed(project, repo, path, res) => {
            let same = match &res {
                Ok(list) => state.knowledge.folders_mut(&project, &repo).listings.get(&path) == Some(list),
                Err(_) => true,
            };
            if let Ok(list) = res {
                state.knowledge.folders_mut(&project, &repo).listings.insert(path, list);
            }
            if same {
                state.unchanged = true;
            }
        }
        Msg::KnowledgeSelect(id) => state.knowledge.selected = id,
        Msg::KnowledgeReload(key) => {
            if let Some((repo, path)) = tab_key_knowledge(&key) {
                if state.knowledge.tabs.contains_key(&key) {
                    state.knowledge.tabs.insert(key.clone(), FileTab { content: Err(String::new()), loading: true });
                    let project = state.selected_id().unwrap_or_default();
                    fx.push(Effect::LoadKnowledgeBody(project, key, repo, path));
                }
            }
        }
        _ => {}
    }
    fx
}
