use super::*;
use crate::copy::{self, Ask, Pane, Source};

impl Shell {
    pub fn copy_ask(&self) -> Ask {
        let pane = pane_of(self.state.active_of(&self.selected_id()));
        let selection = if pane == Pane::Chat { self.selection.borrow().range } else { None };
        let task_selection = if pane == Pane::Task { self.detail_selection.borrow().range } else { None };
        Ask { pane, hovered: if pane == Pane::Chat { self.hover_block } else { None }, selected: if pane == Pane::Chat { self.state.chat(&self.selected_id()).selected_block } else { None }, selection, task_selection }
    }

    pub fn write_clipboard(&mut self, source: Option<Source>, cx: &mut Context<Self>) {
        let Some(source) = source.or_else(|| copy::cmd_c(&self.copy_ask())) else { return };
        let project = self.selected_id();
        let chat = self.state.chat(&project);
        let header = self.detail_selection.borrow().doc.clone();
        let file = match self.state.active_of(&project) {
            CentreTab::File { repo, path } => match self.state.files.tabs.get(&CentreTab::File { repo, path }.key()).map(|t| &t.content) {
                Some(Ok(text)) => Some(text.clone()),
                _ => None,
            },
            CentreTab::Knowledge { repo, path, title } => match self.state.knowledge.tabs.get(&CentreTab::Knowledge { repo, path, title }.key()).map(|t| &t.content) {
                Some(Ok(text)) => Some(text.clone()),
                _ => None,
            },
            _ => None,
        };
        let diff = match self.state.active_of(&project) {
            CentreTab::Task(id) => self.state.task_tabs.get(&id).map(|tt| tt.diffs.values().filter_map(|d| d.as_ref().ok()).cloned().collect::<Vec<_>>().join("\n")),
            _ => None,
        };
        let Some(text) = copy::source_text(&chat.items, source, file.as_deref(), diff.as_deref(), Some(&header.borrow())) else { return };
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        if matches!(source, Source::Block(_) | Source::LastAssistant) {
            self.state.chat_mut(&project).selected_block = None;
        }
        self.copied_flash = Some((source, now_ms()));
        cx.notify();
    }
}

fn pane_of(tab: CentreTab) -> Pane {
    match tab {
        CentreTab::Chat => Pane::Chat,
        CentreTab::File { .. } | CentreTab::Viewer { .. } => Pane::File,
        CentreTab::Knowledge { .. } => Pane::Knowledge,
        CentreTab::Task(_) => Pane::Task,
    }
}

pub(super) fn copy_now(this: &mut Shell, cx: &mut Context<Shell>) {
    this.write_clipboard(None, cx);
}

pub struct DocCache {
    pub session: Option<String>,
    pub items: usize,
    pub keys: Vec<crate::viewport::ItemKey>,
    pub last: u64,
    pub version: u64,
    pub doc: std::rc::Rc<std::cell::RefCell<crate::selection::Doc>>,
}

pub fn select_text(this: &mut Shell, cx: &mut Context<Shell>) -> bool {
    let project = this.selected_id();
    let ask = this.copy_ask();
    if copy::cmd_a(&ask).is_none() {
        return false;
    }
    let doc = std::rc::Rc::new(std::cell::RefCell::new(crate::selection::document(&this.state.chat(&project).items)));
    let version = this.chat_doc.borrow().as_ref().map(|c| c.version).unwrap_or(0);
    this.selection.borrow_mut().set_document(doc, version);
    let ok = this.selection.borrow_mut().select_all();
    if ok {
        this.send(Msg::SelectBlock(project, None), cx);
    }
    ok
}
