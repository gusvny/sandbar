use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewerPage {
    pub at: usize,
    pub of: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewerRows {
    pub shown: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewerState {
    pub pages: BTreeMap<String, ViewerPage>,
    pub rows: BTreeMap<String, ViewerRows>,
    pub failed: BTreeMap<String, String>,
    pub wire: BTreeSet<String>,
}

impl ViewerState {
    pub fn forget(&mut self, path: &str) {
        self.pages.remove(path);
        self.rows.remove(path);
        self.failed.remove(path);
        self.wire.remove(path);
    }
}

impl AppState {
    pub fn repo_file(&self, project: &str, repo: &str, path: &str) -> Option<std::path::PathBuf> {
        let workspace = self.project(project).map(|p| p.workspace.as_str())?;
        if workspace.is_empty() || path.split('/').any(|c| c == "..") || repo.contains("..") {
            return None;
        }
        let mut file = std::path::PathBuf::from(workspace);
        if !repo.is_empty() {
            file.push(repo);
        }
        file.push(path);
        Some(file)
    }

    pub fn viewer_tab_path(tab: &CentreTab) -> Option<&str> {
        match tab {
            CentreTab::Viewer { path } => Some(path),
            _ => None,
        }
    }
}
