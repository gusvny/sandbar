use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Quit {
    #[default]
    Idle,
    Asking,
    Go,
}

#[derive(Debug, Clone, Default)]
pub struct AppState {
    pub cfg: UiConfig,
    pub projects: Vec<Project>,
    pub projects_error: Option<String>,
    pub selected: Option<String>,
    pub health: HealthState,
    pub version: String,
    pub version_build: String,
    pub models: Vec<ModelEntry>,
    pub models_error: bool,
    pub gateway: GatewayState,
    pub tasks: BTreeMap<String, Vec<Task>>,
    pub sessions: BTreeMap<String, Vec<Session>>,
    pub bots: BTreeMap<String, Vec<Bot>>,
    pub bots_known: BTreeSet<String>,
    pub owner_change: Option<bool>,
    pub chat: BTreeMap<String, ChatState>,
    pub chat_open: BTreeMap<String, String>,
    pub tabs: BTreeMap<String, Vec<CentreTab>>,
    pub active_tab: BTreeMap<String, usize>,
    pub task_tabs: BTreeMap<String, TaskTab>,
    pub files: FilesState,
    pub knowledge: KnowledgeState,
    pub rail: RailTab,
    pub rail_dragging: bool,
    pub rail_collapsed: Collapsed,
    pub rail_selected: Option<String>,
    pub rail_done_all: bool,
    pub files_changed_only: bool,
    pub rail_live: Option<f32>,
    pub files_selected: Option<(String, String)>,
    pub sidebar_live: Option<f32>,
    pub sidebar_selected: Option<String>,
    pub since: u64,
    pub polling: bool,
    pub unchanged: bool,
    pub sheet: Option<Sheet>,
    pub menu: Option<TabMenu>,
    pub notice: Option<Notice>,
    pub quit: Quit,
    pub started: bool,
    pub wants: Option<Wants>,
    pub pending: Vec<Msg>,
    pub pending_say: Option<String>,
    pub pending_draft: Option<String>,
    pub pending_paste: Option<(String, Vec<u8>)>,
    pub pending_knowledge: Option<(String, String, String)>,
    pub chat_wants_expand: bool,
    pub full_access_confirmed: BTreeSet<String>,
    pub settings: crate::settings::Settings,
    pub settings_known: bool,
    pub reopen_at: Option<String>,
    pub reopen_at_problem: Option<&'static str>,
    pub reopening: BTreeSet<String>,
    pub live: crate::livehtml::LiveState,
    pub viewer: ViewerState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wants {
    pub project: Option<String>,
    pub session: Option<String>,
    pub task: Option<String>,
    pub rail: Option<RailTab>,
    pub say: Option<String>,
    pub draft: Option<String>,
    pub file: Option<String>,
    pub changed_only: bool,
    pub menu: Option<String>,
    pub add_offer: Option<String>,
    pub rename: bool,
    pub sheet: Option<String>,
    pub add_path: Option<String>,
    pub knowledge: Option<String>,
    pub paste: Option<Vec<u8>>,
    pub close: Option<String>,
}

impl AppState {
    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn selected_id(&self) -> Option<String> {
        let sel = self.selected.clone().or(self.cfg.selected.clone());
        match sel {
            Some(id) if self.projects.iter().any(|p| p.id == id) => Some(id),
            _ => self.projects.first().map(|p| p.id.clone()),
        }
    }

    pub fn selected_project(&self) -> Option<&Project> {
        self.project(&self.selected_id()?)
    }

    pub fn ordered_projects(&self) -> Vec<Project> {
        let mut out = Vec::new();
        for id in &self.cfg.tab_order {
            if let Some(p) = self.project(id) {
                out.push(p.clone());
            }
        }
        for p in &self.projects {
            if !out.iter().any(|q| q.id == p.id) {
                out.push(p.clone());
            }
        }
        out
    }

    pub fn auto_approve_mark(&self) -> bool {
        self.settings_known && self.settings.auto_approves()
    }

    pub fn visible_tabs(&self) -> (Vec<Project>, Vec<Project>) {
        let all = self.ordered_projects();
        let visible: Vec<Project> = all.iter().take(VISIBLE_TABS).cloned().collect();
        let hidden: Vec<Project> = all.iter().skip(VISIBLE_TABS).cloned().collect();
        (visible, hidden)
    }

    pub fn neighbour_of(&self, order: &[String], gone: &str) -> Option<String> {
        let i = order.iter().position(|id| id == gone)?;
        order.iter().skip(i + 1).chain(order.iter().take(i).rev()).find(|id| self.project(id).is_some()).cloned()
    }

    pub fn needs_you(&self, project: &str) -> usize {
        self.tasks.get(project).map(|ts| ts.iter().filter(|t| t.is_open() && t.state == "awaiting_ruling").count()).unwrap_or(0)
    }

    pub fn busy(&self, project: &str) -> bool {
        let task_running = self.tasks.get(project).is_some_and(|ts| ts.iter().any(|t| t.is_open() && !matches!(t.state.as_str(), "awaiting_ruling" | "queued" | "closed" | "")));
        let session_running = self.chat_key(project).and_then(|k| self.chat.get(&k)).is_some_and(|c| c.streaming)
            || self.chat.values().any(|c| c.project == project && c.streaming)
            || self.sessions.get(project).is_some_and(|ss| ss.iter().any(|s| s.busy));
        task_running || session_running
    }

    pub fn tab_mark(&self, project: &str) -> TabMark {
        if self.needs_you(project) > 0 {
            TabMark::Waiting
        } else if self.busy(project) {
            TabMark::Working
        } else {
            TabMark::Quiet
        }
    }

    pub fn hidden_badge_sum(&self) -> usize {
        self.visible_tabs().1.iter().map(|p| self.needs_you(&p.id)).sum()
    }

    pub fn chat_key(&self, project: &str) -> Option<String> {
        match self.chat_open.get(project) {
            Some(id) => Some(id.clone()),
            None if self.chat.contains_key(project) => Some(project.to_owned()),
            None => None,
        }
    }

    pub fn chat_mut(&mut self, project: &str) -> &mut ChatState {
        let open = self.chat_open.get(project).cloned();
        let key = open.clone().unwrap_or_else(|| project.to_owned());
        let c = self.chat.entry(key).or_default();
        if c.project.is_empty() {
            c.project = project.to_owned();
        }
        if c.session_id.is_none() {
            c.session_id = open;
        }
        c
    }

    pub fn chat(&self, project: &str) -> ChatState {
        self.chat_key(project).and_then(|k| self.chat.get(&k)).cloned().unwrap_or_default()
    }

    pub fn open_chat(&mut self, project: &str, id: &str) {
        self.chat_open.insert(project.to_owned(), id.to_owned());
        let c = self.chat.entry(id.to_owned()).or_default();
        c.project = project.to_owned();
        c.session_id = Some(id.to_owned());
    }

    pub(super) fn set_sheet(&mut self, sheet: Option<Sheet>) {
        if self.sheet == Some(Sheet::ConfirmQuit) && sheet != Some(Sheet::ConfirmQuit) {
            crate::quit::dismissed(self);
        }
        self.sheet = sheet;
    }

    pub fn chat_session_mut(&mut self, id: &str) -> &mut ChatState {
        session_chat_mut(self, id)
    }

    pub fn editing_of(&self, project: &str) -> Option<&(String, String)> {
        self.chat.values().filter(|c| c.project == project).find_map(|c| c.editing.as_ref())
    }

    pub fn editing_any(&self) -> Option<&(String, String)> {
        self.chat.values().find_map(|c| c.editing.as_ref())
    }

    pub fn tabs_of(&self, project: &str) -> Vec<CentreTab> {
        let mut t = self.tabs.get(project).cloned().unwrap_or_default();
        if t.first() != Some(&CentreTab::Chat) {
            t.insert(0, CentreTab::Chat);
        }
        t
    }

    pub fn active_of(&self, project: &str) -> CentreTab {
        let tabs = self.tabs_of(project);
        let i = self.active_tab.get(project).copied().unwrap_or(0).min(tabs.len().saturating_sub(1));
        tabs.get(i).cloned().unwrap_or(CentreTab::Chat)
    }

    pub fn shown_task(&self) -> Option<String> {
        let project = self.selected_id()?;
        match self.active_of(&project) {
            CentreTab::Task(id) => Some(id),
            _ => None,
        }
    }

    pub fn open_tab(&mut self, project: &str, tab: CentreTab) {
        let mut tabs = self.tabs_of(project);
        let key = tab.key();
        let idx = match tabs.iter().position(|t| t.key() == key) {
            Some(i) => i,
            None => {
                tabs.push(tab);
                tabs.len() - 1
            }
        };
        self.tabs.insert(project.to_owned(), tabs);
        self.active_tab.insert(project.to_owned(), idx);
    }

    pub fn close_tab(&mut self, project: &str, key: &str) {
        let mut tabs = self.tabs_of(project);
        let Some(i) = tabs.iter().position(|t| t.key() == key) else { return };
        if i == 0 {
            return; // Chat stays
        }
        tabs.remove(i);
        let active = self.active_tab.get(project).copied().unwrap_or(0).min(tabs.len() - 1);
        self.tabs.insert(project.to_owned(), tabs);
        self.active_tab.insert(project.to_owned(), active);
    }

    pub fn task_groups(&self, project: &str) -> (Vec<Task>, Vec<Task>, Vec<Task>, Vec<Task>) {
        let mut waiting = Vec::new();
        let mut queued = Vec::new();
        let mut in_progress = Vec::new();
        let mut done = Vec::new();
        let Some(ts) = self.tasks.get(project) else { return (waiting, queued, in_progress, done) };
        for t in ts {
            match t.outcome() {
                Outcome::WaitingForYou => waiting.push(t.clone()),
                Outcome::Queued => queued.push(t.clone()),
                Outcome::Working => in_progress.push(t.clone()),
                _ => done.push(t.clone()),
            }
        }
        (waiting, queued, in_progress, done)
    }

    pub fn rail_width(&self) -> f32 {
        self.rail_live.unwrap_or(self.cfg.rail_width)
    }

    pub fn sidebar_width(&self) -> f32 {
        self.sidebar_live.unwrap_or(self.cfg.sidebar_width)
    }

    pub fn sidebar_rows(&self, project: &str) -> Vec<crate::sidebar::SidebarRow> {
        let chat = self.chat_key(project).and_then(|k| self.chat.get(&k));
        let looks = self.bot_looks(project);
        crate::sidebar::rows(
            self.sessions.get(project).map(Vec::as_slice).unwrap_or(&[]),
            chat.and_then(|c| c.session_id.as_deref()),
            self.editing_of(project).map(|(id, _)| id.as_str()),
            &self.cfg,
            self.tasks.get(project).map(Vec::as_slice).unwrap_or(&[]),
            self.bots.get(project).map(Vec::as_slice).unwrap_or(&[]),
            &looks,
        )
    }

    pub fn rail_groups(&self, project: &str) -> Vec<(Group, Vec<Task>)> {
        tasklist::groups(self.tasks.get(project).map(Vec::as_slice).unwrap_or(&[]))
    }

    pub fn gateway_section_open(&self) -> bool {
        matches!(&self.sheet, Some(Sheet::Settings { section: SettingsSection::Gateway }))
    }

    pub fn bots_supported(&self, project: &str) -> bool {
        self.bots_known.contains(project)
    }

    pub fn bots_of(&self, project: &str) -> &[Bot] {
        self.bots.get(project).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn bot_names(&self, project: &str) -> BTreeSet<String> {
        let mut names: BTreeSet<String> = BTreeSet::new();
        names.extend(self.bots_of(project).iter().map(|b| b.name.trim().to_owned()).filter(|n| !n.is_empty()));
        names.extend(self.sessions.get(project).into_iter().flatten().filter_map(crate::bot::name_of).map(str::to_owned));
        names.extend(self.chat.values().filter(|c| c.project == project).filter_map(|c| c.bot_name.as_deref()).map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned));
        names.extend(self.tasks.get(project).into_iter().flatten().filter_map(crate::bot::owner).map(str::to_owned));
        names
    }

    pub fn bot_looks(&self, project: &str) -> BTreeMap<String, crate::botlook::Look> {
        crate::botlook::assign(self.bot_names(project).iter().map(String::as_str))
    }

    pub fn bot_line(&self, project: &str) -> Option<String> {
        let chat = self.chat_key(project).and_then(|k| self.chat.get(&k))?;
        let name = chat.bot_name.as_deref().map(str::trim).filter(|n| !n.is_empty())?;
        let goal = chat.bot_goal.as_deref().unwrap_or("");
        let ahead = crate::bot::ahead(self.tasks.get(project).map(Vec::as_slice).unwrap_or(&[]), name);
        crate::bot::session_line(goal, name, ahead)
    }

    pub fn bot_header(&self, project: &str) -> Option<crate::bot::BotHeader> {
        let chat = self.chat_key(project).and_then(|k| self.chat.get(&k))?;
        let name = chat.bot_name.as_deref().map(str::trim).filter(|n| !n.is_empty())?;
        let goal = chat.bot_goal.as_deref().unwrap_or("");
        let ahead = crate::bot::ahead(self.tasks.get(project).map(Vec::as_slice).unwrap_or(&[]), name);
        let mut h = crate::bot::header(goal, name, ahead);
        h.delivery_mode = self.bots.get(project).and_then(|bs| bs.iter().find(|b| b.name == name)).and_then(|b| b.delivery_mode.clone()).unwrap_or_else(|| "off".to_owned());
        Some(h)
    }

    fn open_bot_chat(&self, project: &str) -> Option<&ChatState> {
        let chat = self.chat_key(project).and_then(|k| self.chat.get(&k))?;
        chat.bot_name.as_deref().map(str::trim).filter(|n| !n.is_empty())?;
        Some(chat)
    }

    pub fn open_bot_session(&self, project: &str) -> Option<String> {
        self.open_bot_chat(project).and_then(|c| c.session_id.clone())
    }

    pub fn reopen_action(&self, project: &str) -> Option<(String, crate::settings::Reopen)> {
        let chat = self.open_bot_chat(project)?;
        let id = chat.session_id.clone()?;
        let busy = chat.streaming || self.reopening.contains(&id);
        Some((id.clone(), crate::settings::reopen(true, chat.ended, busy)?))
    }

    pub fn reopen_at_text(&self) -> String {
        self.reopen_at.clone().unwrap_or_else(|| self.settings.threshold_text())
    }

    pub fn wake_groups(&self, project: &str) -> Vec<crate::bot::WakeGroup> {
        let Some(chat) = self.open_bot_chat(project) else { return Vec::new() };
        crate::bot::wake_groups(chat.subscriptions.as_deref(), now_ms())
    }

    pub fn wake_lines(&self, project: &str) -> Vec<String> {
        let Some(chat) = self.open_bot_chat(project) else { return Vec::new() };
        crate::bot::wake_lines(chat.subscriptions.as_deref(), now_ms())
    }

    pub fn wake_summary(&self, project: &str) -> Option<String> {
        let chat = self.open_bot_chat(project)?;
        crate::bot::wake_summary(chat.subscriptions.as_deref(), now_ms())
    }

    pub fn bot_block_open(&self) -> bool {
        self.cfg.bot_block_open
    }

    pub fn round_wake_line(&self, project: &str) -> Option<String> {
        let chat = self.open_bot_chat(project)?;
        let source = round_wake(&chat.items)?;
        Some(crate::bot::round_wake_line(&source))
    }

    pub fn file_rows(&self, project: &str) -> Vec<TreeRow> {
        let Some(repos) = self.project(project).map(|p| p.repositories()) else { return vec![] };
        filetree::assembled(self.files.root(project), &repos, &self.files.repos, self.files_changed_only)
    }

    pub fn knowledge_rows(&self, project: &str) -> Vec<crate::knowledge::Row> {
        let empty = BTreeMap::new();
        let no_folders = BTreeMap::new();
        let history = self.knowledge_history(project);
        crate::knowledge::rows(
            self.knowledge.entries.get(project).map(Vec::as_slice).unwrap_or(&[]),
            self.knowledge.filter,
            &self.knowledge.text,
            self.knowledge.bodies.get(project).unwrap_or(&empty),
            self.knowledge.folders.get(project).unwrap_or(&no_folders),
            self.knowledge.roots(project),
            history.as_ref().map(|(repo, path)| (repo.as_str(), path.as_str())),
            self.knowledge.history_folded(project),
        )
    }

    pub fn knowledge_history(&self, project: &str) -> Option<(String, String)> {
        match self.knowledge.roots(project) {
            Some(roots) => roots.iter().find(|r| r.history).map(|r| (r.repo.clone(), r.path.trim_matches('/').to_owned())),
            None => self.project(project).and_then(crate::knowledge::history_dir),
        }
    }

    pub fn knowledge_visible(&self, project: &str) -> Vec<String> {
        crate::knowledge::visible_ids(&self.knowledge_rows(project))
    }

    pub fn knowledge_entry(&self, project: &str, row: &str) -> Option<KnowledgeEntry> {
        self.knowledge.entries.get(project)?.iter().find(|e| crate::knowledge::row_id(e) == row).cloned()
    }

    pub fn task(&self, id: &str) -> Option<Task> {
        let listed = self.tasks.values().flatten().find(|t| t.id == id).cloned();
        let detail = self.task_tabs.get(id).and_then(|tt| tt.detail.as_ref()).map(|d| d.task.clone());
        match (detail, listed) {
            (Some(d), Some(l)) => Some(Task { state: if d.state.is_empty() { l.state } else { d.state }, approval: if d.approval.is_none() { l.approval } else { d.approval }, prs: if d.prs.is_empty() { l.prs } else { d.prs }, ..d }),
            (Some(d), None) => Some(d),
            (None, l) => l,
        }
    }
}
