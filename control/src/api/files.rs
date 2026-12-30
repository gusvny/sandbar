use super::*;



#[derive(Deserialize)]
pub(super) struct RepoQuery {
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    path: Option<String>,
}

fn repo_dir(loaded: &LoadedProject, repo: Option<&str>) -> Result<PathBuf, Response> {
    let Some(repo) = repo.filter(|r| !r.trim().is_empty()) else {
        let ids: Vec<&str> = loaded.project.repositories.iter().map(|r| r.id.as_str()).collect();
        return Err(err(StatusCode::BAD_REQUEST, "file-refused", format!("repo is required; the project's repositories are {}", ids.join(", "))));
    };
    if !loaded.project.repositories.iter().any(|r| r.id == repo) {
        return Err(err(StatusCode::NOT_FOUND, "repo-not-in-project", format!("repository {repo:?} is not declared in the project file")));
    }
    Ok(PathBuf::from(&loaded.workspace).join(repo))
}

fn file_repo_dir(loaded: &LoadedProject, repo: Option<&str>) -> Result<PathBuf, Response> {
    let roots = crate::knowledge::allowed_repositories(loaded);
    let Some(repo) = repo.filter(|r| !r.trim().is_empty()) else {
        let ids: Vec<&str> = roots.keys().map(String::as_str).collect();
        return Err(err(StatusCode::BAD_REQUEST, "file-refused", format!("repo is required; the project's repositories are {}", ids.join(", "))));
    };
    match roots.get(repo) {
        Some(dir) => Ok(dir.clone()),
        None => Err(err(StatusCode::NOT_FOUND, "repo-not-in-project", format!("repository {repo:?} is not declared in the project file and holds no knowledge or history path"))),
    }
}

pub(super) async fn project_knowledge(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    let Some(p) = s.store.blocking().project(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "project-not-found", format!("project {id:?} is not registered"));
    };
    let loaded = match project::load_workspace(Path::new(&p.workspace)) {
        Ok(l) => l,
        Err(r) => return err(StatusCode::BAD_REQUEST, "project-refused", r.to_string()),
    };
    match (crate::knowledge::entries(&loaded), crate::knowledge::roots(&loaded)) {
        (Ok(entries), Ok(roots)) => Json(json!({ "entries": entries, "roots": roots })).into_response(),
        (Err(e), _) | (_, Err(e)) => err(StatusCode::CONFLICT, "knowledge-refused", format!("{e:#}")),
    }
}

fn root_dir(loaded: &LoadedProject) -> PathBuf {
    PathBuf::from(&loaded.workspace)
}

pub(super) fn root_path(loaded: &LoadedProject, path: &str) -> Result<PathBuf, ApiFault> {
    let root = root_dir(loaded);
    if crate::files::under_sandbar(path) {
        return Err(ApiFault::new(StatusCode::BAD_REQUEST, "path-under-sandbar", format!("{path:?} is under .sandbar/, which sandbar never serves")));
    }
    let full = crate::files::confine_named(&root, path, "project root")
        .map_err(|e| ApiFault::new(StatusCode::BAD_REQUEST, "path-outside-project", e))?;
    let canon_root = root.canonicalize().unwrap_or(root);
    if crate::files::resolves_under_sandbar(&canon_root, &full) {
        return Err(ApiFault::new(StatusCode::BAD_REQUEST, "path-under-sandbar", format!("{path:?} is under .sandbar/, which sandbar never serves")));
    }
    Ok(full)
}

fn repo_path(dir: &Path, path: &str) -> Result<PathBuf, ApiFault> {
    if crate::files::under_sandbar(path) {
        return Err(ApiFault::new(StatusCode::BAD_REQUEST, "path-under-sandbar", format!("{path:?} is under .sandbar/, which sandbar never serves")));
    }
    let full = crate::files::confine(dir, path).map_err(|e| ApiFault::new(StatusCode::BAD_REQUEST, "path-outside-repository", e))?;
    let canon_dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    if crate::files::resolves_under_sandbar(&canon_dir, &full) {
        return Err(ApiFault::new(StatusCode::BAD_REQUEST, "path-under-sandbar", format!("{path:?} is under .sandbar/, which sandbar never serves")));
    }
    Ok(full)
}

fn asks_for_root(q: &RepoQuery) -> bool {
    q.repo.as_deref().is_none_or(|r| r.trim().is_empty())
}

pub(super) async fn list_files(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Query(q): Query<RepoQuery>) -> Response {
    let Some(p) = s.store.blocking().project(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "project-not-found", format!("project {id:?} is not registered"));
    };
    let loaded = match project::load_workspace(Path::new(&p.workspace)) {
        Ok(l) => l,
        Err(r) => return err(StatusCode::BAD_REQUEST, "project-refused", r.to_string()),
    };
    let path = q.path.as_deref().unwrap_or("");
    let root_mode = asks_for_root(&q);
    let full = if root_mode {
        match root_path(&loaded, path) {
            Ok(f) => f,
            Err(e) => return e.response(),
        }
    } else {
        let dir = match repo_dir(&loaded, q.repo.as_deref()) {
            Ok(d) => d,
            Err(e) => return e,
        };
        match repo_path(&dir, path) {
            Ok(f) => f,
            Err(e) => return e.response(),
        }
    };
    match crate::files::list(&full) {
        Ok(mut entries) => {
            if root_mode {
                entries.retain(|e| e.name != ".sandbar");
            }
            Json(json!(entries.iter().map(|e| e.to_value()).collect::<Vec<_>>())).into_response()
        }
        Err(e) => err(StatusCode::NOT_FOUND, "file-refused", format!("{}: {e}", full.display())),
    }
}

pub(super) async fn get_file(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Query(q): Query<RepoQuery>) -> Response {
    let Some(p) = s.store.blocking().project(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "project-not-found", format!("project {id:?} is not registered"));
    };
    let loaded = match project::load_workspace(Path::new(&p.workspace)) {
        Ok(l) => l,
        Err(r) => return err(StatusCode::BAD_REQUEST, "project-refused", r.to_string()),
    };
    let Some(path) = q.path.as_deref().filter(|p| !p.trim().is_empty()) else {
        return err(StatusCode::BAD_REQUEST, "file-refused", "path is required");
    };
    let full = if asks_for_root(&q) {
        match root_path(&loaded, path) {
            Ok(f) => f,
            Err(e) => return e.response(),
        }
    } else {
        let dir = match file_repo_dir(&loaded, q.repo.as_deref()) {
            Ok(d) => d,
            Err(e) => return e,
        };
        match repo_path(&dir, path) {
            Ok(f) => f,
            Err(e) => return e.response(),
        }
    };
    serve_file(path, &full)
}

pub(super) async fn get_picture(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Query(q): Query<RepoQuery>) -> Response {
    let Some(p) = s.store.blocking().project(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "project-not-found", format!("project {id:?} is not registered"));
    };
    let loaded = match project::load_workspace(Path::new(&p.workspace)) {
        Ok(l) => l,
        Err(r) => return err(StatusCode::BAD_REQUEST, "project-refused", r.to_string()),
    };
    let Some(path) = q.path.as_deref().filter(|p| !p.trim().is_empty()) else {
        return err(StatusCode::BAD_REQUEST, "file-refused", "path is required");
    };
    let full = if asks_for_root(&q) {
        match root_path(&loaded, path) {
            Ok(f) => f,
            Err(e) => return e.response(),
        }
    } else {
        let dir = match file_repo_dir(&loaded, q.repo.as_deref()) {
            Ok(d) => d,
            Err(e) => return e,
        };
        match repo_path(&dir, path) {
            Ok(f) => f,
            Err(e) => return e.response(),
        }
    };
    serve_picture(path, &full)
}

fn serve_picture(path: &str, full: &Path) -> Response {
    if full.is_dir() {
        return err(StatusCode::BAD_REQUEST, "file-refused", format!("{path:?} is a directory; list it with /files"));
    }
    let bytes = match std::fs::read(full) {
        Ok(b) => b,
        Err(e) => return err(StatusCode::NOT_FOUND, "file-refused", format!("{}: {e}", full.display())),
    };
    let Some(media_type) = crate::attachments::sniff(&bytes) else {
        return err(StatusCode::UNSUPPORTED_MEDIA_TYPE, "file-not-a-picture", format!("{path} is not a picture sandbar shows inline (png, jpg, gif, webp)"));
    };
    if bytes.len() as u64 > crate::send::MAX_IMAGE_BYTES {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "file-too-large", format!("{path} is {} bytes; sandbar shows pictures up to 20 MB", bytes.len()));
    }
    let name = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_owned());
    Json(json!({ "id": path, "name": name, "media_type": media_type, "bytes": bytes.len(), "data": crate::attachments::base64(&bytes) })).into_response()
}

fn serve_file(path: &str, full: &Path) -> Response {
    if full.is_dir() {
        return err(StatusCode::BAD_REQUEST, "file-refused", format!("{path:?} is a directory; list it with /files"));
    }
    let bytes = match std::fs::read(full) {
        Ok(b) => b,
        Err(e) => return err(StatusCode::NOT_FOUND, "file-refused", format!("{}: {e}", full.display())),
    };
    if bytes.len() as u64 > crate::files::MAX_FILE_BYTES {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "file-too-large", format!("{path} is {} bytes; sandbar serves files up to 1 MiB", bytes.len()));
    }
    if crate::files::is_binary(&bytes) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({ "error": "file-binary", "message": format!("{path} looks like a binary file (NUL bytes); sandbar serves text only"), "kind": "binary", "size": bytes.len() })),
        ).into_response();
    }
    let ct = crate::files::content_type(full);
    ([(axum::http::header::CONTENT_TYPE, ct)], bytes).into_response()
}

pub(super) async fn project_status(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Query(q): Query<RepoQuery>) -> Response {
    let Some(p) = s.store.blocking().project(&id).await.ok().flatten() else {
        return err(StatusCode::NOT_FOUND, "project-not-found", format!("project {id:?} is not registered"));
    };
    let loaded = match project::load_workspace(Path::new(&p.workspace)) {
        Ok(l) => l,
        Err(r) => return err(StatusCode::BAD_REQUEST, "project-refused", r.to_string()),
    };
    if asks_for_root(&q) {
        return err(StatusCode::BAD_REQUEST, "root-not-a-repository", "the project root is not a git checkout; ask a repository's status with repo=<id>");
    }
    let dir = match repo_dir(&loaded, q.repo.as_deref()) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let text = match project::git(&dir, &["status", "--porcelain", "--branch"]) {
        Ok(t) => t,
        Err(e) => return err(StatusCode::CONFLICT, "git-failed", format!("git status in {} failed: {e}", dir.display())),
    };
    let st = crate::files::parse_status(&text);
    Json(json!(st)).into_response()
}
