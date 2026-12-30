#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CentreTab {
    Chat,
    Task(String),
    File { repo: String, path: String },
    Knowledge { repo: String, path: String, title: String },
    Viewer { path: String },
}

impl CentreTab {
    pub fn key(&self) -> String {
        match self {
            CentreTab::Chat => "chat".into(),
            CentreTab::Task(id) => format!("task:{id}"),
            CentreTab::File { repo, path } => format!("file:{repo}:{path}"),
            CentreTab::Viewer { path } => format!("viewer:{path}"),
            CentreTab::Knowledge { repo, path, .. } => format!("know:{repo}:{path}"),
        }
    }

    pub fn knowledge(&self) -> Option<(&str, &str)> {
        match self {
            CentreTab::Knowledge { repo, path, .. } => Some((repo, path)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RailTab {
    #[default]
    Tasks,
    Files,
    Knowledge,
}

use super::actions::Effect;
use super::app::AppState;

#[derive(Debug, Clone, PartialEq)]
pub enum Sheet {
    AddProject {
        path: String,
        error: Option<String>,
        offer: Option<AddOffer>,
    },
    NewTask { title: String, desc: String, workflow: Option<String>, error: Option<String> },
    NewBot { project: String, role: String, model: String, goal: String, name: String, error: Option<String> },
    Land { title: String, desc: String, error: Option<String> },
    Reject { task: String, reason: String, error: Option<String> },
    ConfirmEnd { id: String },
    ConfirmDelete { id: String },
    ConfirmFullAccess { id: String },
    RemoveProject { project: String, force: bool, error: Option<String> },
    Settings { section: SettingsSection },
    ConfirmQuit,
    Picture { source: PictureSource, error: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureSource {
    Attachment { chat: String, id: String, name: String },
    File { project: String, repo: String, path: String },
}

pub fn picture_effects(state: &AppState, source: &PictureSource) -> Vec<Effect> {
    match source {
        PictureSource::Attachment { chat, id, .. } => {
            let session = state.chat.get(chat).and_then(|c| c.session_id.clone()).unwrap_or_else(|| chat.clone());
            vec![Effect::ReadPicture(session, id.clone())]
        }
        PictureSource::File { project, repo, path } => vec![Effect::ReadFilePicture(project.clone(), repo.clone(), path.clone())],
    }
}

impl PictureSource {
    pub fn name(&self) -> &str {
        match self {
            PictureSource::Attachment { name, .. } => name,
            PictureSource::File { path, .. } => path.rsplit('/').next().unwrap_or(path),
        }
    }

    pub fn key(&self) -> String {
        match self {
            PictureSource::Attachment { chat, id, .. } => format!("attachment:{chat}:{id}"),
            PictureSource::File { project, repo, path } => format!("file:{project}:{repo}:{path}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Models,
    Gateway,
    Bots,
}

impl Sheet {
    pub fn key(&self) -> &'static str {
        match self {
            Sheet::AddProject { .. } => "add-project",
            Sheet::NewTask { .. } => "new-task",
            Sheet::NewBot { .. } => "new-bot",
            Sheet::Land { .. } => "land",
            Sheet::Reject { .. } => "reject",
            Sheet::ConfirmEnd { .. } => "end-session",
            Sheet::ConfirmDelete { .. } => "delete-session",
            Sheet::ConfirmFullAccess { .. } => "full-access",
            Sheet::RemoveProject { .. } => "remove-project",
            Sheet::Settings { .. } => "settings",
            Sheet::ConfirmQuit => "quit",
            Sheet::Picture { .. } => "picture",
        }
    }

    pub fn error_ref(&self) -> Option<&String> {
        match self {
            Sheet::AddProject { error, .. } | Sheet::NewTask { error, .. } | Sheet::NewBot { error, .. } | Sheet::Land { error, .. } | Sheet::Reject { error, .. } | Sheet::RemoveProject { error, .. } => error.as_ref(),
            Sheet::ConfirmEnd { .. } | Sheet::ConfirmDelete { .. } | Sheet::ConfirmFullAccess { .. } | Sheet::Settings { .. } | Sheet::ConfirmQuit | Sheet::Picture { .. } => None,
        }
    }

    pub fn error_mut(&mut self) -> Option<&mut Option<String>> {
        Some(match self {
            Sheet::AddProject { error, .. } | Sheet::NewTask { error, .. } | Sheet::NewBot { error, .. } | Sheet::Land { error, .. } | Sheet::Reject { error, .. } | Sheet::RemoveProject { error, .. } => error,
            Sheet::ConfirmEnd { .. } | Sheet::ConfirmDelete { .. } | Sheet::ConfirmFullAccess { .. } | Sheet::Settings { .. } | Sheet::ConfirmQuit | Sheet::Picture { .. } => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AddOffer {
    pub folder: crate::projectfile::Folder,
    pub confirm: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TabMenu {
    Tab { project: String, x: f32, y: f32 },
    More { x: f32, y: f32 },
    Model { x: f32, y: f32 },
    Permission { x: f32, y: f32 },
    SessionList { project: String, x: f32, y: f32 },
    Session { project: String, id: String, x: f32, y: f32 },
    Task { project: String, id: String, x: f32, y: f32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
}
