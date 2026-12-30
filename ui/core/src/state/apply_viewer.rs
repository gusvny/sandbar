use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::OpenViewer { project, path } => {
            if state.project(&project).is_none() || crate::viewer::Target::of(&path).is_none() {
                return fx;
            }
            let path = path.to_string_lossy().into_owned();
            state.viewer.forget(&path);
            state.open_tab(&project, CentreTab::Viewer { path });
        }
        Msg::ViewerReady { path, pages, page } => {
            let of = pages.max(1);
            state.viewer.failed.remove(&path);
            state.viewer.pages.insert(path.clone(), ViewerPage { at: page.min(of - 1), of });
            if state.viewer.wire.contains(&path) {
                fx.push(Effect::ViewerWire { path, on: true });
            }
        }
        Msg::ViewerPage { path, page } => {
            if let Some(shown) = state.viewer.pages.get_mut(&path) {
                shown.at = page.min(shown.of.saturating_sub(1));
            }
        }
        Msg::ViewerRows { path, shown, total } => {
            state.viewer.rows.insert(path, ViewerRows { shown, total });
        }
        Msg::ViewerFailed { path, why } => {
            state.viewer.pages.remove(&path);
            state.viewer.rows.remove(&path);
            state.viewer.failed.insert(path, why);
        }
        Msg::ViewerTurn { path, delta } => {
            if let Some(shown) = state.viewer.pages.get_mut(&path) {
                let next = (shown.at as i64 + i64::from(delta)).clamp(0, shown.of as i64 - 1);
                if usize::try_from(next).map(|next| next != shown.at).unwrap_or(false) {
                    shown.at = next as usize;
                    fx.push(Effect::ViewerGo { path, page: shown.at });
                }
            }
        }
        Msg::ViewerReset { path } => fx.push(Effect::ViewerReset { path }),
        Msg::ViewerWire { path, on } => {
            if on {
                state.viewer.wire.insert(path.clone());
            } else {
                state.viewer.wire.remove(&path);
            }
            fx.push(Effect::ViewerWire { path, on });
        }
        _ => {}
    }
    fx
}
