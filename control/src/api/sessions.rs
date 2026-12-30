use super::*;



pub(super) async fn session_project(s: &Arc<ApiState>, project: &str) -> Result<LoadedProject, Response> {
    let Some(p) = s.store.blocking().project(project).await.ok().flatten() else {
        return Err(err(StatusCode::NOT_FOUND, "project-not-found", format!("project {project:?} is not registered")));
    };
    let loaded = project::load_workspace(Path::new(&p.workspace)).map_err(|r| err(StatusCode::BAD_REQUEST, "project-refused", r.to_string()))?;
    admitted(s, &loaded).await.map_err(|f| f.response())?;
    Ok(loaded)
}

#[derive(Deserialize)]
pub(super) struct PostSession {
    project: String,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    permission: Option<String>,
}

fn title_refusal(e: crate::sessions::TitleError) -> Response {
    let status = if e.code == "session-title-taken" { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST };
    err(status, e.code, e.message)
}

pub(super) fn attachments_view(rows: &[crate::store::AttachmentRow], data_dir: &Path, kind: &str, project: &str, session_id: &str) -> Value {
    json!(rows.iter().map(|a| json!({
        "id": a.id,
        "name": a.name,
        "media_type": a.media_type,
        "bytes": a.bytes,
        "from": a.from,
        "note": a.note,
        "source": a.source,
        "path": crate::attachments::stored_path(data_dir, kind, project, session_id, a).to_string_lossy(),
    })).collect::<Vec<_>>())
}

pub(super) async fn get_attachment(State(s): State<Arc<ApiState>>, AxumPath((id, attachment_id)): AxumPath<(String, String)>) -> Response {
    let session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let row = match s.store.blocking().session_attachment(&id, &attachment_id).await {
        Ok(Some(r)) => r,
        Ok(None) => return err(StatusCode::NOT_FOUND, "attachment-not-found", format!("attachment {attachment_id:?} does not belong to session {id}")),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let path = crate::attachments::stored_path(&s.data_dir, &session.kind, &session.project, &id, &row);
    let data = match tokio::fs::read(&path).await {
        Ok(d) => d,
        Err(e) => return err(StatusCode::NOT_FOUND, "attachment-file-missing", format!("{} is not there: {e}", path.display())),
    };
    Json(crate::attachments::view(&row, &path, &data)).into_response()
}

pub(super) async fn post_session(State(s): State<Arc<ApiState>>, Json(b): Json<PostSession>) -> Response {
    let loaded = match session_project(&s, &b.project).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let role_id = match crate::sessions::session_role_id(&loaded, b.role.as_deref()) {
        Ok(r) => r,
        Err(m) => return err(StatusCode::BAD_REQUEST, "session-refused", m),
    };
    let role = match crate::sessions::resolve_role(&loaded, &role_id) {
        Ok(r) => r,
        Err(m) => return err(StatusCode::BAD_REQUEST, "session-refused", m),
    };
    let catalog = match gateway_catalog(&s).await {
        Ok(m) => m,
        Err(r) => return r,
    };
    let model = match crate::sessions::choose_session_model(b.model.as_deref(), &role, &model_ids(&catalog)) {
        Ok(m) => m,
        Err(m) => return err(StatusCode::BAD_REQUEST, "unknown-model", m),
    };
    let thinking = match b.thinking.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) if sandbar_agent::model::is_thinking_level(t) => t.to_ascii_lowercase(),
        Some(t) => return err(StatusCode::BAD_REQUEST, "thinking-invalid", format!("thinking {t:?} is not a level; use off, minimal, low, medium, high, xhigh or max")),
        None => crate::sessions::choose_session_thinking(&role),
    };
    let permission = match crate::sessions::choose_session_permission(b.permission.as_deref(), &loaded, &role) {
        Ok(p) => p,
        Err(m) => return err(StatusCode::BAD_REQUEST, "permission-invalid", m),
    };
    let token = crate::sessions::new_api_token();
    let token_hash = crate::sessions::api_token_hash(&token);
    let mut row: Option<crate::store::SessionRow> = None;
    for _ in 0..8 {
        let used = match s.store.blocking().open_session_titles(None).await {
            Ok(u) => u,
            Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
        };
        let title = match crate::sessions::choose_session_title(b.title.as_deref(), &used) {
            Ok(t) => t,
            Err(e) => return title_refusal(e),
        };
        let id = crate::ids::new_task_id();
        let path = crate::sessions::chat_transcript_path(&s.data_dir, &loaded.name, &id);
        if let Err(e) = crate::sessions::create_transcript(&path, &id, Path::new(&loaded.workspace)).await {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "session-transcript", format!("{e:#}"));
        }
        let r = crate::store::SessionRow { id: id.clone(), project: loaded.name.clone(), role: role.id.clone(), title, model: model.clone(), thinking: thinking.clone(), permission: permission.clone(), created_at: crate::store::now(), ended_at: None, agent_session: None, gateway_token_id: None, kind: "chat".into(), path: Some(path.to_string_lossy().into_owned()), bot_name: None, bot_goal: None, api_token_hash: Some(token_hash.clone()) , history_window: None, history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None };
        match s.store.blocking().insert_session(&r).await {
            Ok(()) => {
                row = Some(r);
                break;
            }
            Err(e) => {
                if let Some(dir) = path.parent() { let _ = std::fs::remove_dir_all(dir); }
                if !e.to_string().contains("UNIQUE") {
                    return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
                }
            }
        }
    }
    let Some(r) = row else { return err(StatusCode::INTERNAL_SERVER_ERROR, "store", "could not draw a free session id and title") };
    crate::sessions::remember_api_token(&r.id, &token);
    let busy = s.running.get(&r.id).await.is_some();
    let mut v = session_view(&r, &s, None, busy).await;
    v["models_available"] = models_available(&catalog);
    v["token"] = json!(token);
    (StatusCode::OK, Json(v)).into_response()
}

async fn session_view(r: &crate::store::SessionRow, s: &Arc<ApiState>, messages: Option<Vec<crate::store::SessionMessageRow>>, busy: bool) -> Value {
    let preview = match messages.as_ref() {
        Some(msgs) => msgs.iter().rev().find(|m| !m.is_transcript_note()).map(crate::sessions::preview_of),
        None => crate::sessions::session_preview(&s.store, r).await,
    };
    let mut v = crate::sessions::session_view(r, preview, messages);
    v["busy"] = json!(busy);
    v["delivery_mode"] = json!(s.store.delivery_mode_of_session(&r.id).unwrap_or_else(|_| "off".to_owned()));
    v
}

#[derive(Deserialize, Default)]
pub(super) struct SessionsQuery {
    #[serde(default)]
pub(super)     project: Option<String>,
}

pub(super) async fn list_sessions(State(s): State<Arc<ApiState>>, Query(q): Query<SessionsQuery>) -> Response {
    let rows = match s.store.blocking().sessions_of_kinds(q.project.as_deref(), &["chat", "bot"], 200).await {
        Ok(r) => r,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let catalog = s.gateway.catalog().await.unwrap_or_default();
    let mut out = Vec::new();
    for mut r in rows {
        if r.kind == "task" || r.kind == "review" {
            continue;
        }
        if r.path.is_none() {
            let _ = crate::sessions::ensure_session_transcript(&s.store, &s.data_dir, &crate::agent_runtime::SessionInfo::from(&r)).await;
            if let Ok(Some(fresh)) = s.store.blocking().session(&r.id).await { r = fresh; }
        }
        let busy = s.running.get(&r.id).await.is_some();
        let mut v = session_view(&r, &s, None, busy).await;
        v["models_available"] = models_available(&catalog);
        out.push(v);
    }
    Json(json!(out)).into_response()
}

pub(super) async fn load_session(s: &Arc<ApiState>, id: &str) -> Result<crate::store::SessionRow, Response> {
    s.store.blocking().session(id).await.ok().flatten().ok_or_else(|| err(StatusCode::NOT_FOUND, "session-not-found", format!("session {id:?} does not exist")))
}

#[derive(Deserialize, Default)]
pub(super) struct SessionPageQuery {
    #[serde(default)]
pub(super)     before: Option<i64>,
    #[serde(default)]
pub(super)     limit: Option<usize>,
}

fn with_page_fields(v: &mut Value, older: usize, total: usize, limit: usize, cursor: Option<i64>) {
    v["older_count"] = json!(older);
    v["total_messages"] = json!(total);
    v["limit"] = json!(limit);
    v["cursor"] = match cursor {
        Some(id) => json!(id),
        None => Value::Null,
    };
}

pub(super) async fn get_session(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Query(q): Query<SessionPageQuery>) -> Response {
    let mut r = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if r.path.is_none() || r.ended_at.is_none() {
        if let Err(e) = crate::sessions::ensure_session_transcript(&s.store, &s.data_dir, &crate::agent_runtime::SessionInfo::from(&r)).await {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "session-transcript", format!("{e:#}"));
        }
        if let Ok(Some(fresh)) = s.store.blocking().session(&id).await { r = fresh; }
    }
    let msgs = crate::sessions::session_messages_read(&s.store, &r).await.unwrap_or_default();
    let page = match crate::sessions::session_page(msgs, q.before, q.limit) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::BAD_REQUEST, "session-cursor-invalid", e),
    };
    let busy = s.running.get(&id).await.is_some();
    let (older, total, limit, cursor) = (page.older, page.total, page.limit, page.cursor);
    if q.before.is_some() {
        let mut v = crate::sessions::session_view(&r, None, Some(page.messages));
        v["busy"] = json!(busy);
        with_page_fields(&mut v, older, total, limit, cursor);
        super::session_queue::with_queue(&s, &id, &mut v).await;
        return Json(v).into_response();
    }
    let catalog = s.gateway.catalog().await.unwrap_or_default();
    let mut v = session_view(&r, &s, Some(page.messages), busy).await;
    with_page_fields(&mut v, older, total, limit, cursor);
    super::session_queue::with_queue(&s, &id, &mut v).await;
    v["models_available"] = models_available(&catalog);
    let window = crate::gateway::model_window_tokens(&catalog, &r.model);
    let context = crate::sessions::session_context(&s.store, &r, window).await
        .unwrap_or(crate::sessions::ContextUsage { window_tokens: window, ..Default::default() });
    v["context"] = context.view();
    v["attachments"] = attachments_view(&s.store.blocking().session_attachments(&id).await.unwrap_or_default(), &s.data_dir, &r.kind, &r.project, &id);
    v["tasks"] = json!(s.store.blocking().session_task_ids(&id).await.unwrap_or_default());
    Json(v).into_response()
}

#[derive(Deserialize, Default)]
pub(super) struct ChangeSession {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    permission: Option<String>,
}

pub(super) async fn change_session(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Json(b): Json<ChangeSession>) -> Response {
    let mut session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if b.title.is_none() && b.model.is_none() && b.thinking.is_none() && b.permission.is_none() {
        return err(StatusCode::BAD_REQUEST, "session-refused", "title, model, thinking or permission is required");
    }
    if let Some(raw_title) = b.title.as_deref() {
        if let Some(e) = crate::sessions::ended_title_refusal(&session) {
            return err(StatusCode::CONFLICT, e.code, e.message);
        }
        let used = match s.store.blocking().open_session_titles(Some(&id)).await {
            Ok(u) => u,
            Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
        };
        let title = match crate::sessions::choose_session_title(Some(raw_title), &used) {
            Ok(t) => t,
            Err(e) => return title_refusal(e),
        };
        if title != session.title {
            if let Err(e) = crate::sessions::rename_session(&s.store, &s.data_dir, &session, &session.title, &title).await {
                return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
            }
            session.title = title;
        }
    }
    let mut available = None;
    if let Some(raw_model) = b.model.as_deref() {
        if session.ended_at.is_some() {
            return err(StatusCode::CONFLICT, "session-ended", format!("session {id} has ended; its model cannot change"));
        }
        let model = raw_model.trim().to_owned();
        if model.is_empty() {
            return err(StatusCode::BAD_REQUEST, "session-refused", "model is required");
        }
        let catalog = match gateway_catalog(&s).await {
            Ok(m) => m,
            Err(r) => return r,
        };
        if let Err(m) = crate::sessions::check_model(&model, &model_ids(&catalog)) {
            return err(StatusCode::BAD_REQUEST, "unknown-model", m);
        }
        if let Err(e) = crate::sessions::change_session_model(&s.store, &s.data_dir, &session, &model).await {
            return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
        }
        session.model = model;
        available = Some(catalog);
    }
    if let Some(raw_thinking) = b.thinking.as_deref() {
        if session.ended_at.is_some() {
            return err(StatusCode::CONFLICT, "session-ended", format!("session {id} has ended; its thinking cannot change"));
        }
        let thinking = raw_thinking.trim().to_ascii_lowercase();
        if !sandbar_agent::model::is_thinking_level(&thinking) {
            return err(StatusCode::BAD_REQUEST, "thinking-invalid", format!("thinking {raw_thinking:?} is not a level; use off, minimal, low, medium, high, xhigh or max"));
        }
        if thinking != session.thinking {
            if let Err(e) = crate::sessions::change_session_thinking(&s.store, &s.data_dir, &session, &thinking).await {
                return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
            }
            session.thinking = thinking;
        }
    }
    if let Some(raw_permission) = b.permission.as_deref() {
        if session.ended_at.is_some() {
            return err(StatusCode::CONFLICT, "session-ended", format!("session {id} has ended; its permission cannot change"));
        }
        let permission = match crate::sessions::check_session_permission(raw_permission) {
            Ok(p) => p,
            Err(m) => return err(StatusCode::BAD_REQUEST, "permission-invalid", m),
        };
        if permission != session.permission {
            if let Err(e) = crate::sessions::change_session_permission(&s.store, &s.data_dir, &session, &permission).await {
                return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
            }
            session.permission = permission;
        }
    }
    let r = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    let busy = s.running.get(&id).await.is_some();
    let mut v = session_view(&r, &s, None, busy).await;
    if let Some(catalog) = available {
        v["models_available"] = models_available(&catalog);
    }
    Json(v).into_response()
}

async fn end_and_reload(s: &Arc<ApiState>, id: &str) -> Result<(bool, crate::store::SessionRow), Response> {
    let ended_now = crate::sessions::end_session(&s.store, &s.gateway, &s.running, &s.data_dir, id).await.map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, "store", format!("ending session {id} failed: {e:#}")))?;
    let r = load_session(s, id).await?;
    Ok((ended_now, r))
}

pub(super) async fn end_session(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    if let Err(e) = load_session(&s, &id).await {
        return e;
    }
    let (ended_now, r) = match end_and_reload(&s, &id).await {
        Ok(ended) => ended,
        Err(e) => return e,
    };
    let msgs = crate::sessions::session_messages_read(&s.store, &r).await.unwrap_or_default();
    let busy = s.running.get(&id).await.is_some();
    let mut v = session_view(&r, &s, Some(msgs), busy).await;
    v["ended"] = json!(r.ended_at.is_some());
    v["ended_now"] = json!(ended_now);
    v["attachments"] = attachments_view(&s.store.blocking().session_attachments(&id).await.unwrap_or_default(), &s.data_dir, &r.kind, &r.project, &id);
    Json(v).into_response()
}

pub(super) async fn reopen_session(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    let session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if session.ended_at.is_some() {
        return err(StatusCode::CONFLICT, "session-ended", format!("session {id} has ended; open a new one to continue the conversation"));
    }
    if session.kind != "bot" || session.bot_name.is_none() {
        return err(
            StatusCode::CONFLICT,
            "session-not-a-bot",
            format!("session {id} is not a bot's session; in this version only a bot's session is reopened, and a person's own session is not"),
        );
    }
    if s.running.get(&id).await.is_some() {
        return err(StatusCode::CONFLICT, "session-busy", format!("a turn of session {id} is already running; wait for it to end or stop it"));
    }
    let sink = super::sink::SessionSink { state: s.clone() };
    let reopened = crate::reopen::run(&s.store, &sink, &session, None, crate::reopen::StaleReason::Person, chrono::Utc::now()).await;
    let new = match reopened {
        Ok(new) => new,
        Err(message) => return reopen_refused(&message),
    };
    let msgs = crate::sessions::session_messages_read(&s.store, &new).await.unwrap_or_default();
    let mut v = session_view(&new, &s, Some(msgs), false).await;
    v["reopened_from"] = json!(id);
    Json(v).into_response()
}

fn reopen_refused(message: &str) -> Response {
    if message.contains("has no model") {
        return err(StatusCode::CONFLICT, "session-model-missing", format!("{message}; set one with PATCH /v1/sessions/{{id}}"));
    }
    if message.contains("has ended") {
        return err(StatusCode::CONFLICT, "session-ended", message.to_owned());
    }
    if let Some(rest) = message.strip_prefix("session-refused: ") {
        return err(StatusCode::BAD_REQUEST, "session-refused", rest);
    }
    if let Some(rest) = message.strip_prefix("session-transcript: ") {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "session-transcript", rest);
    }
    err(StatusCode::INTERNAL_SERVER_ERROR, "session-reopen-failed", format!("session was not reopened: {message}"))
}

pub(super) async fn delete_session(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    let before = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if !matches!(before.kind.as_str(), "chat" | "bot") {
        return err(StatusCode::CONFLICT, "session-refused", format!("session {id} is a {} transcript, not a conversation; only a chat or a bot session is deleted", before.kind));
    }
    let (ended_now, r) = match end_and_reload(&s, &id).await {
        Ok(ended) => ended,
        Err(e) => return e,
    };
    if s.running.get(&id).await.is_some() {
        return err(StatusCode::CONFLICT, "session-busy", format!("session {id} has ended but its turn is still stopping; nothing is deleted yet, so delete it again in a moment"));
    }
    let mut problems = Vec::new();
    let (attachment_store, attachment_dir, attachment_row) = (s.store.clone(), s.data_dir.clone(), r.clone());
    let attachments_removed = attachment_store
        .blocking()
        .run(move |store| crate::attachments::delete_for_session(store, &attachment_dir, &attachment_row))
        .await
        .map_err(|e| e.to_string())
        .and_then(|inner| inner);
    if let Err(e) = attachments_removed {
        problems.push(format!("removing the attachments failed: {e}"));
    }
    if let Err(e) = crate::sessions::remove_session_files(&s.data_dir, &crate::agent_runtime::SessionInfo::from(&r)) {
        problems.push(format!("removing the transcript failed: {e:#}"));
    }
    if let Err(e) = crate::sessions::remove_session_state(&s.data_dir, &id) {
        problems.push(format!("removing the session state failed: {e:#}"));
    }
    if !problems.is_empty() {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "session-delete-failed", format!("session {id} has ended but is not deleted, and stays in the list: {}", problems.join("; ")));
    }
    if let Err(e) = s.store.blocking().delete_session(&id).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "session-delete-failed", format!("session {id} has ended and its files are gone, but its row could not be removed, so it stays in the list: {e}"));
    }
    s.events.push(&id, "session", json!({ "state": "deleted", "project": r.project }));
    Json(json!({ "id": id, "deleted": true, "ended_now": ended_now })).into_response()
}

#[derive(Deserialize)]
pub(super) struct PostAttachment {
    name: String,
    media_type: String,
    data: String,
}

pub(super) async fn post_attachment(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Json(b): Json<PostAttachment>) -> Response {
    let session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if session.ended_at.is_some() {
        return err(StatusCode::CONFLICT, "session-ended", format!("session {id} has ended; open a new one to attach images"));
    }
    let name = b.name.trim().to_owned();
    if name.is_empty() {
        return err(StatusCode::BAD_REQUEST, "attachment-refused", "name is required");
    }
    let media_type = b.media_type.trim().to_ascii_lowercase();
    let (bytes, _ext) = match crate::attachments::check(&media_type, &b.data) {
        Ok(v) => v,
        Err(m) => return err(StatusCode::BAD_REQUEST, "attachment-refused", m),
    };
    let attachment_id = crate::attachments::new_id();
    if let Err(e) = crate::attachments::save(&s.data_dir, &session.kind, &session.project, &id, &attachment_id, &media_type, &bytes) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "attachment-store-failed", e);
    }
    let row = crate::store::AttachmentRow {
        id: attachment_id.clone(),
        session_id: id.clone(),
        name: name.clone(),
        media_type: media_type.clone(),
        bytes: bytes.len() as i64,
        created_at: crate::store::now(),
        from: crate::attachments::PERSON.to_owned(),
        note: None,
        source: None,
    };
    if let Err(e) = s.store.blocking().insert_session_attachment(&row).await {
        let _ = std::fs::remove_file(crate::attachments::session_dir(&s.data_dir, &session.kind, &session.project, &id).join(format!("{attachment_id}.{}", crate::attachments::extension(&media_type).unwrap_or("bin"))));
        return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
    }
    (StatusCode::OK, Json(json!({
        "id": attachment_id,
        "name": name,
        "media_type": media_type,
        "bytes": row.bytes,
    }))).into_response()
}

pub(super) async fn delete_attachment(State(s): State<Arc<ApiState>>, AxumPath((id, attachment_id)): AxumPath<(String, String)>) -> Response {
    if let Err(e) = load_session(&s, &id).await {
        return e;
    }
    let row = match s.store.blocking().session_attachment(&id, &attachment_id).await {
        Ok(Some(r)) => r,
        Ok(None) => return err(StatusCode::NOT_FOUND, "attachment-not-found", format!("attachment {attachment_id:?} does not belong to session {id}")),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    if let Err(e) = s.store.blocking().delete_session_attachment(&id, &attachment_id).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
    }
    let session = match load_session(&s, &id).await { Ok(v) => v, Err(e) => return e };
    let path = crate::attachments::session_dir(&s.data_dir, &session.kind, &session.project, &id).join(format!("{attachment_id}.{}", crate::attachments::extension(&row.media_type).unwrap_or("bin")));
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "attachment-delete-failed", format!("the attachment row was removed but {} could not be deleted: {e}", path.display())),
    }
    (StatusCode::OK, Json(json!({"id": attachment_id, "removed": true}))).into_response()
}

#[derive(Deserialize)]
pub(super) struct PostMessage {
pub(super)     text: String,
    #[serde(default)]
pub(super)     attachments: Vec<String>,
}

pub(super) async fn post_message(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>, Json(b): Json<PostMessage>) -> Response {
    post_message_inner(s, id, b, None).await
}

pub(super) async fn post_message_inner(s: Arc<ApiState>, id: String, b: PostMessage, mut held: Option<&mut super::session_queue::HeldSend>) -> Response {
    let text = b.text.trim().to_owned();
    if text.is_empty() {
        return err(StatusCode::BAD_REQUEST, "session-refused", "text is required");
    }
    let session = match load_session(&s, &id).await {
        Ok(r) => r,
        Err(e) => return e,
    };
    if session.ended_at.is_some() {
        return err(StatusCode::CONFLICT, "session-ended", format!("session {id} has ended; open a new one to continue the conversation"));
    }
    let loaded = match session_project(&s, &session.project).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let role = match crate::sessions::resolve_role(&loaded, &session.role) {
        Ok(r) => r,
        Err(m) => return err(StatusCode::BAD_REQUEST, "session-refused", m),
    };
    let model = if session.model.trim().is_empty() {
        role.model.clone().unwrap_or_default()
    } else {
        session.model.clone()
    };
    if model.trim().is_empty() {
        return err(StatusCode::CONFLICT, "session-model-missing", format!("session {id} has no model; set one with PATCH /v1/sessions/{id}"));
    }
    let (check_store, check_session, check_ids) = (s.store.clone(), id.clone(), b.attachments.clone());
    let attachment_rows = match check_store
        .blocking()
        .run(move |store| crate::attachments::check_message_attachments(store, &check_session, &check_ids))
        .await
    {
        Ok(Ok(rows)) => rows,
        Ok(Err(m)) => return err(StatusCode::BAD_REQUEST, "attachment-refused", m),
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string()),
    };
    let catalog = s.gateway.catalog().await.unwrap_or_default();
    let vision = catalog.iter().any(|m| m.id == model && m.vision);
    if !attachment_rows.is_empty() {
        if let Some(m) = crate::attachments::vision_refusal(&model, &catalog) {
            return err(StatusCode::BAD_REQUEST, "model-cannot-see-images", m);
        }
    }
    let mut claimed = s.running.claim(&id, &session.project).await.ok();
    if claimed.is_none() {
        let images = if vision {
            let (store, data_dir, kind, project, session_id, ids) = (s.store.clone(), s.data_dir.clone(), session.kind.clone(), session.project.clone(), id.clone(), b.attachments.clone());
            store.blocking().run(move |store| crate::sessions::image_blocks(store, &data_dir, &kind, &project, &session_id, &ids)).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        let steered = match s.running.get(&id).await {
            Some(running) => running.steer(text.clone(), images).await,
            None => Ok(None),
        };
        match steered {
            Ok(Some(_)) => {
                if let Some(held) = held.as_deref_mut() {
                    held.sent = true;
                }
                return (StatusCode::ACCEPTED, Json(json!({ "id": id, "status": "steered", "text": text }))).into_response();
            }
            Ok(None) => {
                claimed = s.running.claim_after(&id, &session.project, crate::sessions::TURN_END_WAIT).await;
                if claimed.is_none() {
                    return err(StatusCode::CONFLICT, "session-busy", format!("a turn of session {id} is already running; wait for it to end or stop it"));
                }
            }
            Err(m) => return err(StatusCode::CONFLICT, "session-busy", m),
        }
    }
    let context = crate::sessions::working_tree_context(&loaded);
    let session = match crate::sessions::ensure_session_transcript(&s.store, &s.data_dir, &crate::agent_runtime::SessionInfo::from(&session)).await {
        Ok(_) => match s.store.blocking().session(&id).await { Ok(Some(fresh)) => fresh, _ => session },
        Err(e) => {
            s.running.release(&id).await;
            return err(StatusCode::INTERNAL_SERVER_ERROR, "session-transcript", format!("{e:#}"));
        }
    };
    let workspace = crate::sessions::session_workspace(&loaded).to_string_lossy().into_owned();
    let permission = crate::sessions::session_turn_permission(&session, &loaded, &role);
    let input = crate::sessions::SessionTurnInput {
        session: id.clone(),
        role: session.role.clone(),
        model: model.clone(),
        user_message_id: 0,
        text: text.clone(),
        source: None,
        context: context.clone(),
        attachments: b.attachments.clone(),
        workspace: PathBuf::from(&workspace),
        role_prompt: role.prompt.clone(),
        preamble: crate::sessions::session_preamble(&workspace),
        permission,
        readonly_git: crate::sessions::session_readonly_git(&loaded, &session),
        vision,
        thinking: session.thinking.clone(),
        bash_timeout_s: crate::types::DEFAULT_SESSION_BASH_TIMEOUT_S,
        job_wait_s: crate::types::DEFAULT_SESSION_JOB_WAIT_S,
        stall_s: crate::types::DEFAULT_SESSION_STALL_S,
        history: crate::agent_runtime::SessionInfo::from(&session).history,
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<crate::sessions::StreamEvent>(64);
    let store = match s.store.reopen() {
        Ok(st) => st,
        Err(e) => {
            s.running.release(&id).await;
            return err(StatusCode::INTERNAL_SERVER_ERROR, "store", e.to_string());
        }
    };
    let gateway = s.gateway.clone();
    let running_map = s.running.clone();
    let data_dir = s.data_dir.clone();
    let sid = id.clone();
    let window = crate::gateway::model_window_tokens(&catalog, &model);
    let tool_ctx = crate::session_tools::SessionToolContext::control(s.clone(), session.clone());
    let sub_ctx = crate::session_tools::SubscriptionToolContext::control(s.clone(), session.clone());
    let act_ctx = crate::session_tools::BotActionToolContext::control(s.clone(), session.clone(), crate::session_tools::RoundStarter::of_source(None));
    let turn_session = crate::agent_runtime::SessionInfo::from(&session);
    tokio::spawn(async move {
        let stream_tx = tx.clone();
        let mut extra_tools = crate::session_tools::task_tools(tool_ctx);
        extra_tools.extend(crate::session_tools::subscription_tools(sub_ctx));
        extra_tools.extend(crate::session_tools::bot_action_tools(act_ctx));
        extra_tools.push(sandbar_agent::guide::tool(s.guide.clone()));
        extra_tools.push(crate::send::tool(store.clone(), data_dir.clone(), session.clone(), input.workspace.clone()));
        let outcome = crate::sessions::run_turn(&store, &gateway, &running_map, &turn_session, &data_dir, &input, extra_tools, move |ev| {
            let _ = stream_tx.try_send(ev);
        })
        .await;
        let mut done = crate::sessions::finish_turn_async(&store, &sid, &outcome, Some(&context), &model).await.unwrap_or_else(|e| json!({ "status": "error", "error": format!("storing the message failed: {e:#}") }));
        if let Ok(Some(row)) = store.blocking().session(&sid).await {
            if let Ok(context_usage) = crate::sessions::session_context(&store, &row, window).await {
                done["context"] = context_usage.view();
            }
        }
        let _ = tx.send(crate::sessions::StreamEvent::Done(done)).await;
        running_map.release(&sid).await;
    });
    if let Some(held) = held.as_deref_mut() {
        held.sent = true;
    }
    let body = axum::body::Body::from_stream(futures::stream::unfold(rx, |mut rx| async move {
        match rx.recv().await {
            Some(ev) => Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(ev.frame())), rx)),
            None => None,
        }
    }));
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "text/event-stream"), (axum::http::header::CACHE_CONTROL, "no-cache")],
        body,
    ).into_response()
}

pub(crate) fn round_input(
    session: &crate::store::SessionRow,
    role: &crate::sessions::RoleSpec,
    text: String,
    source: Option<Value>,
    context: String,
    permission: String,
    workspace: &str,
) -> crate::sessions::SessionTurnInput {
    crate::sessions::SessionTurnInput {
        session: session.id.clone(),
        role: session.role.clone(),
        model: session.model.clone(),
        user_message_id: 0,
        history: crate::agent_runtime::SessionInfo::from(session).history,
        text,
        source,
        context,
        attachments: Vec::new(),
        workspace: PathBuf::from(workspace),
        role_prompt: role.prompt.clone(),
        preamble: crate::sessions::session_preamble(workspace),
        permission,
        readonly_git: Vec::new(),
        vision: false,
        thinking: session.thinking.clone(),
        bash_timeout_s: crate::types::DEFAULT_SESSION_BASH_TIMEOUT_S,
        job_wait_s: crate::types::DEFAULT_SESSION_JOB_WAIT_S,
        stall_s: crate::types::DEFAULT_SESSION_STALL_S,
    }
}

struct RoundStart {
    session: crate::store::SessionRow,
    input: crate::sessions::SessionTurnInput,
    context: String,
    tool_ctx: crate::session_tools::SessionToolContext,
    sub_ctx: crate::session_tools::SubscriptionToolContext,
    act_ctx: crate::session_tools::BotActionToolContext,
}

#[allow(clippy::too_many_arguments)]
async fn round_start(s: &Arc<ApiState>, loaded: &LoadedProject, role: &crate::sessions::RoleSpec, session: crate::store::SessionRow, text: String, source: Option<Value>, starter: crate::session_tools::RoundStarter) -> Result<RoundStart, String> {
    let context = crate::sessions::working_tree_context(loaded);
    crate::sessions::ensure_session_transcript(&s.store, &s.data_dir, &crate::agent_runtime::SessionInfo::from(&session))
        .await
        .map_err(|e| format!("session-transcript: {e:#}"))?;
    let session = s.store.blocking().session(&session.id).await.ok().flatten().unwrap_or(session);
    let workspace = crate::sessions::session_workspace(loaded).to_string_lossy().into_owned();
    let permission = crate::sessions::session_turn_permission(&session, loaded, role);
    let mut input = round_input(&session, role, text, source.clone(), context.clone(), permission, &workspace);
    input.readonly_git = crate::sessions::session_readonly_git(loaded, &session);
    Ok(RoundStart {
        tool_ctx: crate::session_tools::SessionToolContext::control(s.clone(), session.clone()),
        sub_ctx: crate::session_tools::SubscriptionToolContext::control(s.clone(), session.clone()),
        act_ctx: crate::session_tools::BotActionToolContext::control(s.clone(), session.clone(), starter),
        session,
        input,
        context,
    })
}

pub async fn start_session_round(
    s: &Arc<ApiState>,
    session: crate::store::SessionRow,
    text: String,
    source: Option<Value>,
) -> Result<tokio::sync::mpsc::Receiver<crate::sessions::StreamEvent>, String> {
    let starter = crate::session_tools::RoundStarter::of_source(source.as_ref());
    start_session_round_as(s, session, text, source, starter, None).await
}

pub async fn start_session_round_as(
    s: &Arc<ApiState>,
    session: crate::store::SessionRow,
    text: String,
    source: Option<Value>,
    starter: crate::session_tools::RoundStarter,
    settled: Option<tokio::sync::oneshot::Sender<crate::sessions::TurnOutcome>>,
) -> Result<tokio::sync::mpsc::Receiver<crate::sessions::StreamEvent>, String> {
    if session.ended_at.is_some() {
        return Err(format!("session {} has ended; it cannot be woken", session.id));
    }
    let loaded = session_project(s, &session.project).await.map_err(response_message)?;
    let role = crate::sessions::resolve_role(&loaded, &session.role).map_err(|m| format!("session-refused: {m}"))?;
    let model = if session.model.trim().is_empty() { role.model.clone().unwrap_or_default() } else { session.model.clone() };
    if model.trim().is_empty() {
        return Err(format!("session {} has no model", session.id));
    }
    let mut session = session;
    if session.model.trim().is_empty() {
        session.model = model.clone();
    }
    let project = session.project.clone();
    let sid = session.id.clone();
    let (tx, rx) = tokio::sync::mpsc::channel::<crate::sessions::StreamEvent>(64);
    let store = s.store.reopen().map_err(|e| format!("store: {e}"))?;
    let claim = s.running.claim(&sid, &project).await.ok();
    let started = match claim {
        Some(_) => match round_start(s, &loaded, &role, session.clone(), text.clone(), source.clone(), starter).await {
            Ok(started) => Some(started),
            Err(e) => {
                s.running.release(&sid).await;
                return Err(e);
            }
        },
        None => None,
    };
    let gateway = s.gateway.clone();
    let running_map = s.running.clone();
    let data_dir = s.data_dir.clone();
    let api = s.clone();
    let turn_sid = sid.clone();
    let turn_turns = running_map.clone();
    let mut settled = settled;
    tokio::spawn(async move {
        running_map
            .run_under_claim(&sid, &project, claim, move |_running| async move {
                let ended = store.blocking().session(&turn_sid).await.ok().flatten().is_none_or(|row| row.ended_at.is_some());
                let started = match (started, ended) {
                    (_, true) => None,
                    (Some(started), false) => Some(started),
                    (None, false) => match round_start(&api, &loaded, &role, session, text, source, starter).await {
                        Ok(started) => Some(started),
                        Err(e) => {
                            eprintln!("[scheduler] the wake-up queued for session {turn_sid} could not start: {e}");
                            None
                        }
                    },
                };
                let Some(started) = started else { return };
                let turn_session = crate::agent_runtime::SessionInfo::from(&started.session);
                let RoundStart { input, context, tool_ctx, sub_ctx, act_ctx, .. } = started;
                let stream_tx = tx.clone();
                let mut extra_tools = crate::session_tools::task_tools(tool_ctx.clone());
                extra_tools.extend(crate::session_tools::subscription_tools(sub_ctx));
                extra_tools.extend(crate::session_tools::bot_action_tools(act_ctx));
                extra_tools.push(sandbar_agent::guide::tool(api.guide.clone()));
                extra_tools.push(crate::send::tool(store.clone(), data_dir.clone(), started.session.clone(), input.workspace.clone()));
                let outcome = crate::sessions::run_turn(&store, &gateway, &turn_turns, &turn_session, &data_dir, &input, extra_tools, move |ev| {
                    let _ = stream_tx.try_send(ev);
                })
                .await;
                let mut done = crate::sessions::finish_turn_async(&store, &turn_sid, &outcome, Some(&context), &model).await.unwrap_or_else(|e| json!({ "status": "error", "error": format!("storing the message failed: {e:#}") }));
                if let Ok(Some(row)) = store.blocking().session(&turn_sid).await {
                    if let Ok(context_usage) = crate::sessions::session_context(&store, &row, 1_000_000).await {
                        done["context"] = context_usage.view();
                    }
                }
                let _ = tx.send(crate::sessions::StreamEvent::Done(done)).await;
                if let Some(settled) = settled.take() {
                    let _ = settled.send(outcome);
                }
            })
            .await;
    });
    Ok(rx)
}

fn response_message(r: Response) -> String {
    format!("refused with HTTP {}", r.status())
}

pub(super) async fn stop_session(State(s): State<Arc<ApiState>>, AxumPath(id): AxumPath<String>) -> Response {
    if let Err(e) = load_session(&s, &id).await {
        return e;
    }
    let stopped = crate::sessions::stop_turn(&s.running, &id).await;
    (StatusCode::OK, Json(json!({ "id": id, "stopped": stopped }))).into_response()
}
