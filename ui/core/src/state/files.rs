use super::*;

#[derive(Debug, Clone, Default)]
pub struct RepoFiles {
    pub status: Option<RepoStatus>,
    pub status_error: Option<String>,
    pub listings: BTreeMap<String, Vec<FileEntry>>,
    pub open: BTreeSet<String>,
    pub errors: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct FileTab {
    pub content: Result<String, String>,
    pub loading: bool,
}

impl Default for FileTab {
    fn default() -> Self {
        FileTab { content: Err(String::new()), loading: false }
    }
}

pub fn file_absolute(workspace: &str, repositories: &[String], repo: &str, path: &str) -> Option<String> {
    let base = if repo.is_empty() {
        repositories.is_empty().then(|| workspace.trim_end_matches('/').to_owned())?
    } else if repositories.iter().any(|r| r == repo) {
        format!("{}/{}", workspace.trim_end_matches('/'), repo)
    } else {
        return None;
    };
    Some(format!("{base}/{}", path.trim_start_matches('/')))
}

#[derive(Debug, Clone, Default)]
pub struct FilesState {
    pub repos: BTreeMap<String, RepoFiles>,
    pub roots: BTreeMap<String, RepoFiles>,
    pub tabs: BTreeMap<String, FileTab>,
}

impl FilesState {
    pub(super) fn tree_mut(&mut self, project: &str, repo: &str) -> &mut RepoFiles {
        if repo.is_empty() {
            self.roots.entry(project.to_owned()).or_default()
        } else {
            self.repos.entry(repo.to_owned()).or_default()
        }
    }

    pub fn root(&self, project: &str) -> Option<&RepoFiles> {
        self.roots.get(project)
    }
}
