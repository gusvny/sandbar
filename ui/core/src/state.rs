//! The whole app state and its reducers: pure functions from actions (responses, events,
//! user input) to state plus the effects to run next. Nothing here opens a window or a
//! socket, so the headless scenarios and the unit tests drive the same code the window does.

use crate::api::{ApiError, Client};
use crate::model::*;
use crate::filetree::{self, TreeRow};
use crate::gateway::{Cut, GatewayState, HealthReport, LatencyReport, Report, UsageReport};
use crate::railgrip;
use crate::tasklist::{self, Collapsed, Group};
use crate::turn::{Next, Phase, Turn, TurnEvent};
use crate::viewport::{item_edits, remap_row, ItemKey};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

// ---- palette ----------------------------------------------------------------

/// The fixed palette: a project's colour is picked by its order among known projects and
/// then stored, so the order can change without the colour moving.
pub const PALETTE: &[(&str, &str)] = &[
    ("blue", "#2f6fed"),
    ("orange", "#d9730d"),
    ("green", "#1f8a4c"),
    ("violet", "#6b46c1"),
    ("teal", "#0e8a8a"),
    ("pink", "#c2367a"),
    ("brown", "#8b5a2b"),
    ("slate", "#5a6b7b"),
];

pub const VISIBLE_TABS: usize = 6;

/// Assign colours to projects without one, by order; unknown stored names fall back.
pub fn assign_colours(cfg: &mut UiConfig, projects: &[Project]) {
    let mut used: BTreeSet<String> = cfg.colours.values().filter(|c| PALETTE.iter().any(|(n, _)| n == c)).cloned().collect();
    for p in projects {
        if cfg.colours.get(&p.id).is_none_or(|c| !PALETTE.iter().any(|(n, _)| n == c)) {
            let next = PALETTE.iter().find(|(n, _)| !used.contains(*n)).map(|(n, _)| *n).unwrap_or("blue");
            cfg.colours.insert(p.id.clone(), next.to_owned());
            used.insert(next.to_owned());
        }
    }
}

pub fn colour_hex(cfg: &UiConfig, id: &str) -> &'static str {
    let name = cfg.colours.get(id).map(String::as_str).unwrap_or("blue");
    PALETTE.iter().find(|(n, _)| *n == name).map(|(_, h)| *h).unwrap_or("#2f6fed")
}


mod tabs;
mod chat;
mod queue;
mod apply_queue;
mod tasks;
mod files;
mod knowledge;
mod health;
mod app;
mod actions;
mod apply_shell;
mod apply_projects;
mod apply_sessions;
mod apply_navigation;
mod apply_chat;
mod apply_tasks;
mod apply_files;
mod apply_gateway;
mod apply_knowledge;
mod apply_sheets;
mod apply_viewer;
mod viewer;

pub use tabs::{CentreTab, RailTab, Sheet, SettingsSection, AddOffer, TabMenu, Notice, PictureSource, picture_effects};
pub use crate::model::Queued;
pub use chat::{ToolRow, AssistantPart, ChatItem, Delivery, Hole, reminder_subject, round_wake, meter_line, meter_turn, details_present, details_summary, details_row, Outbox, assistant_text, assistant_thinking, assistant_tools, assistant_tool_count, assistant_tool, assistant_tool_mut, assistant_is_blank, assistant_files, files_push, is_picture_path, is_markdown_path, message_parts, message_parts_with, message_shown, is_live, person_message, person_taken, person_not_sent, person_withdrawn, person_stands, sending_text, unsent_at, same_images, Reader, ChatState, item_keys, HELD_MESSAGES, HELD_CHARS};
pub use tasks::{TaskTab};
pub use files::{RepoFiles, FileTab, FilesState, file_absolute};
pub use knowledge::{KnowledgeState};
pub use viewer::{ViewerPage, ViewerRows, ViewerState};
pub use health::{Health, HealthState};
pub use app::{Quit, AppState, Wants};
pub use actions::{Msg, STREAM_COALESCE_MS, is_stream_delta, TabMark, SidebarKey, RailKey, Effect, QueueChange};
use queue::{reconcile_queue, queue_after_change, queue_fix_choices, queue_flush, queue_floor, queue_maybe_pump, queue_resync, queue_settle, queue_take_view, reorder, reset_queue, take_back, taken_by_the_answer};

pub fn projects_touched(state: &AppState, events: &[Event]) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for e in events {
        if e.task.is_empty() || e.kind == "project" {
            set.extend(state.projects.iter().map(|p| p.id.clone()));
            continue;
        }
        if e.kind == "session" {
            match state.sessions.iter().find(|(_, ss)| ss.iter().any(|s| s.id == e.task)) {
                Some((p, _)) => {
                    set.insert(p.clone());
                }
                None => {
                    set.extend(state.projects.iter().map(|p| p.id.clone()));
                }
            }
            continue;
        }
        match state.tasks.iter().find(|(_, ts)| ts.iter().any(|t| t.id == e.task)) {
            Some((p, _)) => {
                set.insert(p.clone());
            }
            None => {
                set.extend(state.projects.iter().map(|p| p.id.clone()));
            }
        }
    }
    set
}

pub fn now_ms() -> i64 {
    #[cfg(feature = "fixtures")]
    if let Some(now) = crate::fixtures::held_now_ms() {
        return now;
    }
    chrono::Utc::now().timestamp_millis()
}

fn stamp_live(tasks: &mut [Task], at_ms: i64) {
    for t in tasks.iter_mut() {
        if t.live.is_some() && t.live_at_ms == 0 {
            t.live_at_ms = at_ms;
        }
    }
}

fn keep_live_stamps(old: Option<&[Task]>, new: &mut [Task]) {
    let Some(old) = old else { return };
    for t in new.iter_mut() {
        if let Some(o) = old.iter().find(|o| o.id == t.id) {
            if o.live == t.live && o.live_at_ms != 0 {
                t.live_at_ms = o.live_at_ms;
            }
        }
    }
}

fn project_of_session(state: &AppState, id: &str) -> String {
    state.sessions.iter().find(|(_, ss)| ss.iter().any(|s| s.id == id)).map(|(p, _)| p.clone())
        .or_else(|| state.chat_open.iter().find(|(_, v)| v.as_str() == id).map(|(p, _)| p.clone()))
        .or_else(|| state.chat.get(id).map(|c| c.project.clone()).filter(|p| !p.is_empty()))
        .unwrap_or_default()
}

fn session_chat_key(state: &AppState, id: &str) -> String {
    if let Some(open) = state.chat_open.get(id) {
        return open.clone();
    }
    if state.chat.contains_key(id) {
        return id.to_owned();
    }
    state.chat.iter().find(|(_, c)| c.session_id.as_deref() == Some(id)).map(|(k, _)| k.clone()).unwrap_or_else(|| id.to_owned())
}

pub fn session_key(state: &AppState, id: &str) -> String {
    session_chat_key(state, id)
}

fn session_chat_mut<'a>(state: &'a mut AppState, id: &str) -> &'a mut ChatState {
    let key = session_chat_key(state, id);
    let project = project_of_session(state, id);
    let c = state.chat.entry(key).or_default();
    if c.session_id.is_none() {
        c.session_id = Some(id.to_owned());
    }
    if c.project.is_empty() && !project.is_empty() {
        c.project = project;
    }
    c
}

fn chat_project(state: &AppState, key: &str) -> String {
    if state.chat_open.contains_key(key) || state.sessions.contains_key(key) {
        return key.to_owned();
    }
    if let Some(p) = state.chat.get(key).map(|c| c.project.clone()).filter(|p| !p.is_empty()) {
        return p;
    }
    let p = project_of_session(state, key);
    if p.is_empty() {
        key.to_owned()
    } else {
        p
    }
}

pub fn reduce(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let fx = reduce_action(state, action);
    live_sync(state);
    fx
}

fn live_sync(state: &mut AppState) {
    let Some(p) = state.selected_id() else {
        state.live.clear();
        return;
    };
    let session = state.chat_open.get(&p).cloned();
    let for_ = (p, session);
    let active = matches!(state.active_of(&for_.0), CentreTab::Chat);
    let covered = state.sheet.is_some() || state.menu.is_some() || state.live.tooltip;
    let live = &mut state.live;
    if live.for_.as_ref() != Some(&for_) || !active {
        live.for_ = Some(for_);
        live.clear();
    }
    live.covered = covered;
}

fn set_pane_default(tt: &mut TaskTab, task: &crate::model::Task, reason: Option<&str>) {
    let phase = crate::taskpane::phase(task, reason);
    if tt.pane_phase == Some(phase) {
        return;
    }
    if tt.pane_phase.is_none() && tt.pane.is_some() {
        tt.pane_phase = Some(phase);
        return;
    }
    tt.pane = Some(crate::taskpane::default_for(phase));
    tt.pane_phase = Some(phase);
}

fn reduce_action(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    let mut unchanged = true;
    let pending = std::mem::take(&mut state.pending);
    for a in pending {
        state.unchanged = false;
        fx.extend(reduce(state, a));
        unchanged &= state.unchanged;
    }
    state.unchanged = false;
    fx.extend(apply_action(state, action));
    unchanged &= state.unchanged;
    state.unchanged = unchanged;
    fx
}


fn apply_action(state: &mut AppState, action: Msg) -> Vec<Effect> {
    match action {
        Msg::Start | Msg::Tick | Msg::ModelsLoaded (..) | Msg::OwnerChangeProbed (..) | Msg::BotsLoaded (..) | Msg::SetAppearance (..) | Msg::SettingsSection (..) | Msg::SetAutoReopen (..) | Msg::SetAutoApproveMerges (..) | Msg::ReopenAtTyped (..) | Msg::ReopenAtSet | Msg::SettingsLoaded (..) | Msg::SettingsKept (..) | Msg::SetModel (..) | Msg::ModelSet (..) | Msg::SetPermission (..) | Msg::PermissionSet (..) | Msg::Noop | Msg::LiveLayout { .. } | Msg::LiveAttachFailed (..) | Msg::LiveWheel (..) | Msg::LiveNavigate { .. } | Msg::LiveEscape | Msg::LiveTooltip (..) | Msg::OpenLive (..) | Msg::OpenExternal (..) | Msg::OpenPath (..) | Msg::RevealPath (..) | Msg::CopyPath (..) | Msg::SaveFileAs (..) | Msg::ConfigSaved | Msg::StatusLoaded (..) | Msg::ToggleHealthDetails | Msg::HealthRetry => apply_shell::apply(state, action),
        Msg::ProjectsLoaded (..) | Msg::ProjectAdded (..) | Msg::ProjectRemoved (..) | Msg::FolderExamined (..) | Msg::OfferCreate | Msg::ProjectFileWritten (..) | Msg::TasksLoaded (..) | Msg::SessionsLoaded (..) => apply_projects::apply(state, action),
        Msg::EventsLoaded (..) | Msg::SessionLoaded (..) | Msg::LoadOlderChat (..) | Msg::SessionPageLoaded (..) | Msg::LoadGap (..) | Msg::GapPageLoaded (..) | Msg::SubscriptionsLoaded (..) | Msg::SessionCreated (..) | Msg::BotCreated (..) | Msg::SessionReopened (..) | Msg::ReopenSession (..) | Msg::ClearGoal (..) | Msg::GoalCleared (..) | Msg::SetBotDelivery (..) | Msg::BotDeliverySaved (..) | Msg::OpenNewBot (..) | Msg::BotRole (..) | Msg::BotModel (..) | Msg::AssignTask (..) | Msg::OwnerSet (..) | Msg::PickSession (..) | Msg::NewSession (..) | Msg::EndSession (..) | Msg::DeleteSession (..) | Msg::SessionEnded (..) | Msg::SessionDeleted (..) => apply_sessions::apply(state, action),
        Msg::SelectProject (..) | Msg::ReorderTab { .. } | Msg::OpenTab (..) | Msg::CloseTab (..) | Msg::CloseActiveTab | Msg::ShowRail (..) | Msg::ToggleGroup (..) | Msg::ToggleBotBlock | Msg::ShowMoreDone | Msg::RailKey (..) | Msg::RailSelect (..) | Msg::RailResize (..) | Msg::RailDragEnd | Msg::RailReset | Msg::SidebarResize (..) | Msg::SidebarDragEnd | Msg::SidebarReset | Msg::SidebarKey (..) | Msg::SidebarSelect (..) => apply_navigation::apply(state, action),
        Msg::SetDraft (..) | Msg::SendDraft (..) | Msg::QueueSelect (..) | Msg::QueueBeginEdit (..) | Msg::QueueCancelEdit (..) | Msg::QueueSaveEdit (..) | Msg::QueueDelete (..) | Msg::QueueMove (..) | Msg::QueuePostNow (..) | Msg::QueueClear (..) | Msg::QueueSendRemaining (..) | Msg::QueueDiscardRemaining (..) | Msg::QueueChanged (..) | Msg::QueueLoaded (..) | Msg::QueueSent (..) | Msg::QueueTaken (..) | Msg::QueueSteered (..) | Msg::QueueGone (..) | Msg::QueueNeedsVision (..) | Msg::PasteImage (..) | Msg::AttachmentUploaded (..) | Msg::RemoveAttachment (..) | Msg::RemoveFailedAttachment (..) | Msg::AttachmentRemoved (..) | Msg::SwitchForVision (..) | Msg::SendNeedsVision (..) | Msg::TurnStarted (..) | Msg::SendSteered (..) | Msg::SendAgain (..) | Msg::UnsentDrop (..) | Msg::ChatEvent (..) | Msg::StreamFailed (..) | Msg::DismissTurnError (..) | Msg::TurnStopped (..) | Msg::StopTurn (..) | Msg::ToggleTool (..) | Msg::ToggleToolGroup (..) | Msg::ToggleEarlierSteps (..) | Msg::ToggleSessionStrip (..) | Msg::SelectBlock (..) | Msg::ToggleUsage (..) => apply_chat::apply(state, action),
        Msg::TaskCreated (..) | Msg::TaskLoaded (..) | Msg::DiffLoaded (..) | Msg::ActivitiesLoaded (..) | Msg::UsageLoaded (..) | Msg::Decided (..) | Msg::Approve (..) | Msg::Continue (..) | Msg::Continued (..) | Msg::Reject (..) | Msg::Canceled (..) | Msg::CancelTask (..) | Msg::FrontTask (..) | Msg::Fronted (..) | Msg::ToggleFinding (..) | Msg::ToggleReviewNotes (..) | Msg::ToggleReviewHistory (..) | Msg::ToggleChecksEarlier (..) | Msg::SelectTaskTab (..) | Msg::SelectDiffRepo (..) | Msg::ReopenTask (..) | Msg::SelectDiffFile (..) => apply_tasks::apply(state, action),
        Msg::RepoStatusLoaded (..) | Msg::DirListed (..) | Msg::FileLoaded (..) | Msg::ReloadFile (..) | Msg::FilesSelect (..) | Msg::ToggleDir (..) | Msg::FilesChangedOnly (..) => apply_files::apply(state, action),
        Msg::KnowledgeLoaded (..) | Msg::KnowledgeBodyLoaded (..) | Msg::KnowledgeFilter (..) | Msg::KnowledgeText (..) | Msg::KnowledgeTextSettled (..) | Msg::KnowledgeSearchBodyLoaded (..) | Msg::KnowledgeToggleDir (..) | Msg::KnowledgeDirListed (..) | Msg::KnowledgeSelect (..) | Msg::KnowledgeReload (..) => apply_knowledge::apply(state, action),
        Msg::GatewayCut (..) | Msg::GatewayHealthLoaded (..) | Msg::GatewayUsageLoaded (..) | Msg::GatewayLatencyLoaded (..) => apply_gateway::apply(state, action),
        Msg::OpenViewer { .. } | Msg::ViewerReady { .. } | Msg::ViewerPage { .. } | Msg::ViewerRows { .. } | Msg::ViewerFailed { .. } | Msg::ViewerTurn { .. } | Msg::ViewerReset { .. } | Msg::ViewerWire { .. } => apply_viewer::apply(state, action),
        Msg::OpenSheet (..) | Msg::SheetUpdate (..) | Msg::SheetTyped (..) | Msg::ToggleRemoveForce | Msg::SheetSubmit | Msg::CloseSheet | Msg::QuitRequested | Msg::Escape | Msg::OpenMenu (..) | Msg::CloseMenu | Msg::EditSession (..) | Msg::RenameSession (..) | Msg::SessionRenamed (..) | Msg::DismissNotice | Msg::LandFromChat (..) | Msg::OpenPicture (..) | Msg::PictureRead (..) | Msg::FilePictureRead (..) => apply_sheets::apply(state, action),
    }
}

/// A refusal in the words the server sent; its code only when it sent none.
pub fn plain_error(e: &ApiError) -> String {
    match e {
        ApiError::Refused { message, .. } if !message.trim().is_empty() => message.trim().to_owned(),
        _ => e.to_string(),
    }
}

/// Give a session a name: the one asked for, else the first sea animal not used by the
/// project's open sessions (their server titles and their local names, among the sessions
/// already listed and among the local names kept for the project).
fn name_session(state: &mut AppState, project: &str, id: &str, title: String) {
    let title = if title.trim().is_empty() {
        let mut used: BTreeSet<String> = state.sessions.get(project).into_iter().flatten().filter(|s| !s.ended).flat_map(|s| s.title.clone().into_iter().chain(state.cfg.titles.get(&s.id).cloned())).collect();
        used.extend(state.cfg.titles.iter().filter(|(sid, _)| !state.sessions.get(project).is_some_and(|ss| ss.iter().any(|s| &s.id == *sid as &str && s.ended))).map(|(_, t)| t.clone()));
        crate::names::pick(&used).to_owned()
    } else {
        title.trim().to_owned()
    };
    state.cfg.titles.insert(id.to_owned(), title);
}

fn used_bot_names(state: &AppState, project: &str) -> BTreeSet<String> {
    let mut used: BTreeSet<String> = state.bots_of(project).iter().map(|b| b.name.clone()).collect();
    used.extend(state.sessions.get(project).into_iter().flatten().filter(|s| !s.ended).flat_map(|s| s.title.clone().into_iter().chain(s.bot_name.clone())).chain(state.cfg.titles.values().cloned()));
    for task in state.tasks.get(project).into_iter().flatten() {
        for worktree in &task.worktrees {
            for key in ["branch", "merge_source"] {
                if let Some(name) = worktree.get(key).and_then(Value::as_str).and_then(|b| b.strip_prefix("bot/")) {
                    used.insert(name.to_owned());
                }
            }
        }
    }
    used
}

/// The listings the changed-only view still needs for a repository.
fn list_missing_dirs(state: &AppState, project: &str, repo: &str) -> Vec<Effect> {
    state.files.repos.get(repo).map(|rf| filetree::missing_dirs(rf).into_iter().map(|dir| Effect::ListDir(project.to_owned(), repo.to_owned(), dir)).collect()).unwrap_or_default()
}

/// A key in the Files tree: the flattened rows are the walk; Right expands, Left folds or
/// goes up to the parent, Enter opens a file or toggles a directory.
fn files_key(state: &mut AppState, project: &str, key: RailKey) -> Vec<Effect> {
    let rows = state.file_rows(&project);
    let cur = state.files_selected.clone();
    if key != RailKey::Open {
        let (next, toggle) = filetree::key_step(&rows, cur.as_ref().map(|(r, p)| (r.as_str(), p.as_str())), match key {
            RailKey::Up => filetree::Key::Up,
            RailKey::Down => filetree::Key::Down,
            RailKey::Right => filetree::Key::Right,
            RailKey::Open | RailKey::Left => filetree::Key::Left,
        });
        state.files_selected = next;
        if let (Some((repo, _)), Some(path)) = (&state.files_selected, toggle) {
            return reduce(state, Msg::ToggleDir(project.to_owned(), repo.clone(), path));
        }
        return vec![];
    }
    let pick = cur.clone().or_else(|| rows.first().map(|r| (r.repo.clone(), r.path.clone())));
    state.files_selected = pick.clone();
    match pick.and_then(|(repo, path)| rows.iter().find(|r| r.repo == repo && r.path == path).map(|r| (repo, r.clone()))) {
        Some((repo, row)) if row.dir => reduce(state, Msg::ToggleDir(project.to_owned(), repo, row.path)),
        Some((repo, row)) => reduce(state, Msg::OpenTab(project.to_owned(), CentreTab::File { repo, path: row.path })),
        None => vec![],
    }
}

/// A key in the session sidebar: up and down move the selection over the rows (wrapping),
/// Enter opens the selected session (the first row when nothing is selected).
fn sidebar_key(state: &mut AppState, key: SidebarKey) -> Vec<Effect> {
    let Some(project) = state.selected_id() else { return vec![] };
    let ids: Vec<String> = state.sidebar_rows(&project).into_iter().map(|r| r.id).collect();
    match key {
        SidebarKey::Up => state.sidebar_selected = crate::sidebar::moved_selection(&ids, state.sidebar_selected.as_deref(), -1),
        SidebarKey::Down => state.sidebar_selected = crate::sidebar::moved_selection(&ids, state.sidebar_selected.as_deref(), 1),
        SidebarKey::Open => {
            if state.sidebar_selected.as_ref().is_none_or(|id| !ids.contains(id)) {
                state.sidebar_selected = ids.first().cloned();
            }
            if let Some(id) = state.sidebar_selected.clone() {
                return reduce(state, Msg::PickSession(project, id));
            }
        }
    }
    vec![]
}

/// A key in the rail: in the task list, up and down move the selection over the rows on
/// screen and Enter opens the selected task (the first row when nothing is selected).
fn rail_key(state: &mut AppState, key: RailKey) -> Vec<Effect> {
    let Some(project) = state.selected_id() else { return vec![] };
    if state.rail == RailTab::Files {
        return files_key(state, &project, key);
    }
    if state.rail == RailTab::Knowledge {
        return knowledge_key(state, &project, key);
    }
    let visible = tasklist::visible_ids(&state.rail_groups(&project), &state.rail_collapsed);
    match key {
        RailKey::Up => state.rail_selected = tasklist::moved_selection(&visible, state.rail_selected.as_deref(), -1),
        RailKey::Down => state.rail_selected = tasklist::moved_selection(&visible, state.rail_selected.as_deref(), 1),
        RailKey::Open => {
            if state.rail_selected.as_ref().is_none_or(|id| !visible.contains(id)) {
                state.rail_selected = visible.first().cloned();
            }
            if let Some(id) = state.rail_selected.clone() {
                return reduce(state, Msg::OpenTab(project, CentreTab::Task(id)));
            }
        }
        RailKey::Right | RailKey::Left => {}
    }
    vec![]
}

fn knowledge_key(state: &mut AppState, project: &str, key: RailKey) -> Vec<Effect> {
    let rows = state.knowledge_rows(project);
    let visible = crate::knowledge::visible_ids(&rows);
    let selected = |state: &AppState| state.knowledge.selected.as_ref().and_then(|id| rows.iter().find(|r| r.id == *id)).cloned();
    match key {
        RailKey::Up | RailKey::Down => {
            let delta = if key == RailKey::Up { -1 } else { 1 };
            state.knowledge.selected = crate::knowledge::moved_selection(&visible, state.knowledge.selected.as_deref(), delta);
        }
        RailKey::Right | RailKey::Left => {
            if let Some(row) = selected(state).filter(|r| r.dir && r.expandable) {
                if row.open == (key == RailKey::Left) {
                    return reduce(state, Msg::KnowledgeToggleDir(row.repo, row.path));
                }
            }
        }
        RailKey::Open => {
            if state.knowledge.selected.as_ref().is_none_or(|id| !visible.contains(id)) {
                state.knowledge.selected = visible.first().cloned();
            }
            if let Some(row) = selected(state) {
                if row.dir {
                    if row.expandable {
                        return reduce(state, Msg::KnowledgeToggleDir(row.repo, row.path));
                    }
                } else {
                    let title = row.entry.as_ref().map(crate::knowledge::row_title).unwrap_or(&row.name).to_owned();
                    return reduce(state, Msg::OpenTab(project.to_owned(), CentreTab::Knowledge { repo: row.repo, path: row.path, title }));
                }
            }
        }
    }
    vec![]
}

/// The repository and path a knowledge tab's key names (`know:<repo>:<path>`).
pub fn tab_key_knowledge(key: &str) -> Option<(String, String)> {
    let rest = key.strip_prefix("know:")?;
    let (repo, path) = rest.split_once(':')?;
    Some((repo.to_owned(), path.to_owned()))
}

/// A message goes out as a new turn: it shows at once as the person's message.
fn start_turn(c: &mut ChatState, sid: &str, _project: &str, next: Vec<Next>, attachments: Vec<String>) -> Vec<Effect> {
    let Some(Next::Send(text)) = next.first() else { return Vec::new() };
    let text = text.clone();
    c.items.push(person_message(c.newest_held(), text.clone(), attachments.clone(), false, Some(Delivery::Sending)));
    vec![Effect::StreamMessage(sid.to_owned(), _project.to_owned(), text, attachments)]
}

/// Why an upload failed, in words: a named refusal's message, else the error's.
fn attach_error_words(e: &ApiError) -> String {
    match e {
        ApiError::Refused { message, .. } if !message.trim().is_empty() => message.clone(),
        other => other.to_string(),
    }
}

fn turn_ended(state: &mut AppState, key: &str) -> Vec<Effect> {
    let sid = {
        let c = session_chat_mut(state, key);
        let _ = c.turn.on(TurnEvent::StreamEnded);
        c.queue_owed.clear();
        c.streaming = c.turn.is_running();
        if !c.streaming {
            c.turn_started_ms = None;
            queue_settle(c);
        }
        if !c.streaming && c.queue_in_flight.is_some() { c.session_id.clone() } else { None }
    };
    match sid {
        Some(sid) => vec![Effect::LoadSession(sid)],
        None => Vec::new(),
    }
}

fn load_files_for_selected(state: &AppState) -> Vec<Effect> {
    let mut fx = Vec::new();
    if let Some(p) = state.selected_project() {
        // The project root is the top level of the tree; its own entries are listed once.
        let root_loaded = state.files.roots.get(&p.id).is_some_and(|rf| rf.listings.contains_key("") || rf.errors.contains_key(""));
        if !root_loaded {
            fx.push(Effect::ListDir(p.id.clone(), String::new(), String::new()));
        }
        for r in p.repositories() {
            fx.push(Effect::LoadRepoStatus(p.id.clone(), r.clone()));
            let loaded = state.files.repos.get(&r).is_some_and(|rf| rf.listings.contains_key("") || rf.errors.contains_key(""));
            if !loaded {
                fx.push(Effect::ListDir(p.id.clone(), r.clone(), String::new()));
            }
        }
    }
    fx
}

/// The knowledge list of the selected project, when it was not read yet (or failed).
fn load_knowledge_for_selected(state: &AppState) -> Vec<Effect> {
    match state.selected_id() {
        Some(p) if !state.knowledge.entries.contains_key(&p) => vec![Effect::LoadKnowledge(p)],
        _ => vec![],
    }
}

fn load_knowledge_dirs(state: &mut AppState, project: &str) -> Vec<Effect> {
    let mut fx = Vec::new();
    let starts: BTreeMap<String, BTreeSet<String>> = {
        let Some(entries) = state.knowledge.entries.get(project) else { return fx };
        match state.knowledge.roots(project) {
            Some(roots) => {
                let mut wanted: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
                for r in crate::knowledge::top_roots(roots) {
                    if !entries.iter().any(|e| e.repo == r.repo && e.path == r.path) {
                        wanted.entry(r.repo).or_default().insert(r.path);
                    }
                }
                wanted
            }
            None => entries.iter().fold(BTreeMap::new(), |mut acc: BTreeMap<String, BTreeSet<String>>, e| {
                acc.entry(e.repo.clone()).or_default().insert(String::new());
                acc
            }),
        }
    };
    for (repo, roots) in starts {
        let f = state.knowledge.folders_mut(project, &repo);
        for root in &roots {
            if f.seeded.insert(root.clone()) {
                f.open.insert(root.clone());
            }
        }
        let mut dirs: BTreeSet<String> = f.listings.keys().cloned().collect();
        dirs.extend(roots);
        for dir in dirs {
            fx.push(Effect::ListKnowledgeDir(project.to_owned(), repo.clone(), dir));
        }
    }
    fx
}

// ---- perform ----------------------------------------------------------------

/// Run one effect against the API (blocking). Actions produced along the way (a stream's
/// frames) go to `sink`; the final action is returned to be reduced. `SaveConfig` writes
/// the config file.
pub fn perform(effect: &Effect, client: &crate::api::Client, cfg_path: &std::path::Path, cfg: &UiConfig, sink: &mut dyn FnMut(Msg)) -> Msg {
    use crate::api::ApiError;
    use crate::api::{QueuedFrame, QueuedReply};
    match effect {
        Effect::SaveConfig => {
            let _ = std::fs::create_dir_all(cfg_path.parent().unwrap_or(cfg_path));
            let _ = std::fs::write(cfg_path, serde_json::to_vec_pretty(cfg).unwrap_or_default());
            Msg::ConfigSaved
        }
        Effect::LoadStatus => {
            match client.status_raw() {
                Ok(raw) => Msg::StatusLoaded(serde_json::from_str::<Status>(&raw).map_err(|e| ApiError::Bad(e.to_string())), raw),
                Err(e) => Msg::StatusLoaded(Err(e), String::new()),
            }
        }
        Effect::LoadProjects => Msg::ProjectsLoaded(load_projects(client)),
        Effect::AddProject(ws) => Msg::ProjectAdded(client.add_project(ws)),
        Effect::RemoveProject(id, force) => Msg::ProjectRemoved(id.clone(), client.remove_project(id, *force)),
        Effect::LoadTasks(p) => Msg::TasksLoaded(p.clone(), client.tasks(p)),
        Effect::LoadAllTasks => Msg::Tick,
        Effect::LoadSessions(p) => Msg::SessionsLoaded(p.clone(), client.sessions(p)),
        Effect::LoadBots(p) => Msg::BotsLoaded(p.clone(), client.bots(p)),
        Effect::CreateBot(p, role, name, goal, model) => Msg::BotCreated(client.new_bot(p, role, name, goal, model)),
        Effect::ProbeOwnerChange => Msg::OwnerChangeProbed(client.owner_change_supported()),
        Effect::SetTaskOwner(id, owner) => Msg::OwnerSet(id.clone(), Box::new(client.set_task_owner(id, owner.as_deref()))),
        Effect::LoadSession(id) => Msg::SessionLoaded(client.session(id)),
        Effect::LoadSessionPage(id, before) => Msg::SessionPageLoaded(id.clone(), client.session_page(id, *before)),
        Effect::LoadSessionGap(id, before) => Msg::GapPageLoaded(id.clone(), *before, client.session_page(id, *before)),
        Effect::LoadSubscriptions(id) => Msg::SubscriptionsLoaded(id.clone(), client.subscriptions(id)),
        Effect::CreateSession(p, r) => Msg::SessionCreated(client.new_session(p, r)),
        Effect::EndSession(id) => Msg::SessionEnded(id.clone(), client.end_session(id)),
        Effect::DeleteSession(id) => Msg::SessionDeleted(id.clone(), client.delete_session(id)),
        Effect::ReopenSession(id) => Msg::SessionReopened(id.clone(), client.reopen_session(id)),
        Effect::ClearGoal(project, name) => Msg::GoalCleared(client.clear_bot_goal(project, name)),
        Effect::SetBotDelivery(project, name, mode) => Msg::BotDeliverySaved(project.clone(), name.clone(), mode.clone(), client.set_bot_delivery(name, mode)),
        Effect::LoadSettings => Msg::SettingsLoaded(client.settings()),
        Effect::SaveSettings(patch) => Msg::SettingsKept(client.set_settings(patch.clone())),
        Effect::RenameSession(id, title) => Msg::SessionRenamed(id.clone(), client.rename_session(id, title)),
        Effect::SetModel(id, model) => Msg::ModelSet(id.clone(), client.set_model(id, model)),
        Effect::SetPermission(id, permission) => Msg::PermissionSet(id.clone(), client.set_permission(id, permission)),
        Effect::LoadModels => Msg::ModelsLoaded(client.models()),
        Effect::LoadGatewayHealth => Msg::GatewayHealthLoaded(client.gateway_health()),
        Effect::LoadGatewayUsage(cut) => {
            let until = now_ms() / 1000;
            Msg::GatewayUsageLoaded(*cut, client.gateway_usage(*cut, until - crate::gateway::WINDOW_S, until))
        }
        Effect::LoadGatewayLatency => {
            let until = now_ms() / 1000;
            Msg::GatewayLatencyLoaded(client.gateway_latency(until - crate::gateway::WINDOW_S, until))
        }
        Effect::ExamineFolder(path, code, message) => Msg::FolderExamined(crate::projectfile::next_step(code, message, path)),
        Effect::WriteProjectFile(path) => match crate::projectfile::examine(path).and_then(|f| crate::projectfile::write_new(&f)) {
            Ok(()) => Msg::ProjectFileWritten(Ok(())),
            Err(e) => Msg::ProjectFileWritten(Err(e)),
        },
        Effect::StreamMessage(id, _project, text, attachments) => {
            let key = id.clone();
            sink(Msg::TurnStarted(key.clone()));
            let r = client.stream_message_opened(id, text, &attachments, &mut |ev| sink(Msg::ChatEvent(key.clone(), ev)));
            match r {
                Ok(crate::api::SteerReply::Sent) => Msg::Noop,
                Ok(crate::api::SteerReply::Steered) => Msg::SendSteered(key, text.clone(), attachments.clone()),
                // A model that does not see images: the composer keeps the chips and says so.
                Err(ApiError::Refused { code, message, .. }) if crate::attach::is_no_vision_code(&code) => Msg::SendNeedsVision(key, code, message),
                Err(e) => Msg::StreamFailed(key, e),
            }
        }
        Effect::UploadAttachment(id, _project, name, media_type, data) => Msg::AttachmentUploaded(id.clone(), name.clone(), client.upload_attachment(id, name, media_type, &data).map_err(|e| attach_error_words(&e))),
        Effect::DeleteAttachment(id, attachment) => Msg::AttachmentRemoved(id.clone(), attachment.clone(), client.delete_attachment(id, attachment)),
        Effect::Queue(sid, _project, change) => {
            let answer = match &change {
                QueueChange::Hold { text, attachments } => client.hold_message(sid, text, attachments),
                QueueChange::Edit { id, text } => client.edit_queued(sid, *id, text),
                QueueChange::Delete(id) => client.delete_queued(sid, *id),
                QueueChange::Order(ids) => client.order_queued(sid, ids),
                QueueChange::Discard => client.discard_queued(sid),
            };
            Msg::QueueChanged(sid.clone(), Box::new(change.clone()), answer)
        }
        Effect::QueueLoad(id) => Msg::QueueLoaded(id.clone(), client.load_queue(id)),
        Effect::QueueSend(id, _project, qid) => {
            let key = id.clone();
            let reply = client.send_queued(id, *qid, &mut |frame| match frame {
                QueuedFrame::Began => {
                    sink(Msg::QueueTaken(key.clone(), *qid));
                    sink(Msg::TurnStarted(key.clone()));
                }
                QueuedFrame::Event(ev) => sink(Msg::ChatEvent(key.clone(), ev)),
            });
            Msg::QueueSent(key, *qid, reply)
        }
        Effect::QueueStart(id, _project, qid) => {
            let key = id.clone();
            sink(Msg::TurnStarted(key.clone()));
            match client.send_queued(id, *qid, &mut |frame| match frame {
                QueuedFrame::Began => sink(Msg::QueueTaken(key.clone(), *qid)),
                QueuedFrame::Event(ev) => sink(Msg::ChatEvent(key.clone(), ev)),
            }) {
                Ok(QueuedReply::Sent) => Msg::Noop,
                Ok(QueuedReply::Steered) => Msg::QueueSteered(key, *qid),
                Ok(QueuedReply::Gone(view)) => Msg::QueueGone(key, *qid, view),
                Err(ApiError::Refused { code, message, .. }) if crate::attach::is_no_vision_code(&code) => Msg::QueueNeedsVision(key, *qid, code, message),
                Err(e) => Msg::StreamFailed(key, e),
            }
        }
        Effect::StopTurn(id) => Msg::TurnStopped(client.stop_session(id)),
        Effect::PollEvents(since) => Msg::EventsLoaded(client.events(*since)),
        Effect::NewTask(p, title, desc, wf) => Msg::TaskCreated(client.new_task(p, title, desc, wf.as_deref())),
        Effect::LoadTask(id) => Msg::TaskLoaded(id.clone(), Box::new(client.task(id))),
        Effect::LoadDiff(id, repo) => Msg::DiffLoaded(id.clone(), repo.clone(), client.diff(id, repo)),
        Effect::LoadActivities(id) => Msg::ActivitiesLoaded(id.clone(), client.activities(id)),
        Effect::LoadUsage(id) => Msg::UsageLoaded(id.clone(), client.usage(id)),
        Effect::Approve(id) => Msg::Decided(id.clone(), Box::new(client.approve(id))),
        Effect::Continue(id) => Msg::Continued(id.clone(), Box::new(client.continue_task(id))),
        Effect::Reject(id, reason) => Msg::Decided(id.clone(), Box::new(client.reject(id, reason))),
        Effect::CancelTask(id) => Msg::Canceled(id.clone(), client.cancel_task(id)),
        Effect::FrontTask(id) => Msg::Fronted(id.clone(), client.front_task(id)),
        Effect::LoadRepoStatus(p, r) => Msg::RepoStatusLoaded(p.clone(), r.clone(), client.repo_status(p, r)),
        Effect::ListDir(p, r, path) => Msg::DirListed(p.clone(), r.clone(), path.clone(), client.list_dir(p, r, path)),
        Effect::ListKnowledgeDir(p, r, path) => Msg::KnowledgeDirListed(p.clone(), r.clone(), path.clone(), client.list_dir(p, r, path)),
        Effect::LoadFile(p, r, path) => Msg::FileLoaded(p.clone(), r.clone(), path.clone(), client.file(p, r, path)),
        Effect::ReadPicture(id, attachment) => Msg::PictureRead(id.clone(), attachment.clone(), client.read_attachment(id, attachment)),
        Effect::ReadFilePicture(p, r, path) => Msg::FilePictureRead(p.clone(), r.clone(), path.clone(), client.file_picture(p, r, path)),
        Effect::SaveFileAs(path, name) => {
            let _ = (path, name);
            Msg::Noop
        }
        Effect::LoadKnowledge(p) => Msg::KnowledgeLoaded(p.clone(), client.knowledge(p)),
        Effect::LoadKnowledgeBody(p, key, r, path) => Msg::KnowledgeBodyLoaded(key.clone(), client.file(p, r, path)),
        Effect::LoadKnowledgeSearchBody(p, key, r, path) => Msg::KnowledgeSearchBodyLoaded(p.clone(), key.clone(), client.file(p, r, path)),
        Effect::OpenExternal(open) => {
            // The system's `open`: a browser for a URL, the default application for a file. An
            // inline block has no file, so its HTML is written under the data directory first.
            // Nothing is opened (and nothing written) against the fake control plane (the
            // real-event tests assert the effect, not the browser).
            #[cfg(not(feature = "fixtures"))]
            {
                let target = match open {
                    crate::livehtml::Open::Path(path) => Some((path.clone(), false)),
                    crate::livehtml::Open::Reveal(path) => Some((path.clone(), true)),
                    crate::livehtml::Open::Url(url) => Some((std::path::PathBuf::from(url), false)),
                    crate::livehtml::Open::Html(key, html) => open_inline(key, html).map(|p| (p, false)),
                };
                if let Some((target, reveal)) = target {
                    std::thread::spawn(move || {
                        let _ = std::process::Command::new("open").args(reveal.then_some("-R")).arg(&target).status();
                    });
                }
            }
            #[cfg(feature = "fixtures")]
            let _ = open;
            Msg::Noop
        }
        Effect::ViewerGo { .. } | Effect::ViewerReset { .. } | Effect::ViewerWire { .. } => Msg::Noop,
    }
}

/// An inline block's HTML as a file under the data directory (`live/<key>.html`), for `open`.
#[cfg(not(feature = "fixtures"))]
fn open_inline(key: &str, html: &str) -> Option<std::path::PathBuf> {
    let dir = crate::api::data_dir().join("live");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{}.html", key.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>()));
    std::fs::write(&path, html).ok()?;
    Some(path)
}

/// The bodies a search needs: every listed row that the title, the tags and the task did not
/// already match and whose body is not on hand, asked for once per session.
fn load_knowledge_bodies(state: &mut AppState, project: &str) -> Vec<Effect> {
    if !crate::knowledge::searching(&state.knowledge.text) {
        return Vec::new();
    }
    let entries = state.knowledge.entries.get(project).cloned().unwrap_or_default();
    let mut fx = Vec::new();
    for e in entries {
        // A row the metadata already matches is in the list whatever its body says.
        if crate::knowledge::matches_text(&e, &state.knowledge.text, None) {
            continue;
        }
        let key = crate::knowledge::row_id(&e);
        if state.knowledge.bodies.get(project).is_some_and(|b| b.contains_key(&key)) || !state.knowledge.bodies_asked.insert((project.to_owned(), key.clone())) {
            continue;
        }
        fx.push(Effect::LoadKnowledgeSearchBody(project.to_owned(), key, e.repo.clone(), e.path.clone()));
    }
    fx
}

/// The project list: `GET /v1/projects` gives the registered rows, then each project's
/// file comes from `GET /v1/projects/{id}` (the list endpoint has only the row fields).
pub fn load_projects(client: &Client) -> Result<Vec<Project>, ApiError> {
    let mut out = Vec::new();
    for row in client.list_projects()? {
        match client.project(&row.id) {
            Ok(mut p) => {
                // The row is authoritative for the list fields; the project view may not
                // repeat all of them.
                if p.workspace.is_empty() {
                    p.workspace = row.workspace;
                }
                if p.created_at.is_empty() {
                    p.created_at = row.created_at;
                }
                if p.last_opened_at.is_none() {
                    p.last_opened_at = row.last_opened_at;
                }
                out.push(p);
            }
            Err(_) => {
                // A project the file no longer loads is still a tab: the row keeps it there
                // and the server's reason shows instead of a workspace.
                out.push(Project {
                    id: row.id.clone(),
                    name: row.id,
                    workspace: row.workspace,
                    created_at: row.created_at,
                    last_opened_at: row.last_opened_at,
                    ..Default::default()
                })
            }
        }
    }
    Ok(out)
}

/// A refusal of Add project in plain words (the control plane's reason follows).
pub fn add_refusal_text(e: &ApiError) -> String {
    format!("{}: {}", crate::strings::t("add.refused"), e.message())
}

/// The model a project's role names in its project file, when it names one.
pub fn role_model(project: &Project, role: &str) -> Option<String> {
    project.project.get("roles")?.get(role)?.get("model")?.as_str().map(str::to_owned).filter(|m| !m.trim().is_empty())
}

pub fn model_first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(80).collect()
}

#[cfg(test)]
mod tests;
