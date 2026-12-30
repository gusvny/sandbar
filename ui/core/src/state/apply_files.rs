use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::RepoStatusLoaded(project, repo, res) => {
            let r = state.files.repos.entry(repo.clone()).or_default();
            match res {
                Ok(s) => r.status = Some(s),
                Err(e) => r.status_error = Some(e.to_string()),
            }
            if state.files_changed_only {
                fx.extend(list_missing_dirs(state, &project, &repo));
            }
        }
        Msg::DirListed(project, repo, path, res) => {
            let r = state.files.tree_mut(&project, &repo);
            match res {
                Ok(l) => {
                    r.listings.insert(path.clone(), l);
                    if !state.files_changed_only || !path.is_empty() {
                        r.open.insert(path.clone());
                    }
                }
                Err(e) => {
                    r.errors.insert(path.clone(), e.to_string());
                }
            }
            if state.files_changed_only {
                fx.extend(list_missing_dirs(state, &project, &repo));
            }
            let _ = project;
        }
        Msg::FileLoaded(project, repo, path, res) => {
            let key = CentreTab::File { repo: repo.clone(), path: path.clone() }.key();
            if state.files.tabs.get(&key).is_some_and(|t| t.loading) {
                state.files.tabs.insert(key, FileTab { content: res.map_err(|e| e.to_string()), loading: false });
                if is_picture_path(&path) {
                    fx.push(Effect::ReadFilePicture(project, repo, path));
                }
            }
        }
        Msg::ReloadFile(project, repo, path) => {
            let key = CentreTab::File { repo: repo.clone(), path: path.clone() }.key();
            if state.files.tabs.contains_key(&key) {
                state.files.tabs.insert(key, FileTab { content: Err(String::new()), loading: true });
                fx.push(Effect::LoadFile(project, repo, path));
            }
        }
        Msg::FilesSelect(repo, path) => state.files_selected = Some((repo, path)),
        Msg::ToggleDir(project, repo, path) => {
            state.files_selected = Some((repo.clone(), path.clone()));
            let r = state.files.tree_mut(&project, &repo);
            let changed_only_dir = state.files_changed_only && !repo.is_empty() && !path.is_empty() && filetree::changed_map(r.status.as_ref()).keys().any(|p| p.starts_with(&format!("{path}/")));
            if r.open.contains(&path) {
                if !changed_only_dir {
                    r.open.remove(&path);
                }
            } else {
                r.open.insert(path.clone());
                if !r.listings.contains_key(&path) && !r.errors.contains_key(&path) {
                    fx.push(Effect::ListDir(project, repo, path));
                }
            }
        }
        Msg::FilesChangedOnly(on) => {
            state.files_changed_only = on;
            if let Some(p) = state.selected_id() {
                for repo in state.project(&p).map(|p| p.repositories()).unwrap_or_default() {
                    if state.files.repos.get(&repo).is_none_or(|rf| rf.status.is_none() && rf.status_error.is_none()) {
                        fx.push(Effect::LoadRepoStatus(p.clone(), repo.clone()));
                    }
                    fx.extend(list_missing_dirs(state, &p, &repo));
                }
            }
        }
        _ => {}
    }
    fx
}
