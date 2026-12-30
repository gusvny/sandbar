use super::*;

#[derive(Debug, Clone, Default)]
pub struct TaskTab {
    pub detail: Option<TaskDetail>,
    pub rejected: Option<bool>,
    pub diffs: BTreeMap<String, Result<String, String>>,
    pub diff_file: BTreeMap<String, String>,
    pub diff_repo: Option<String>,
    pub activities: Vec<Activity>,
    pub usage: Option<crate::usage::TaskUsage>,
    pub loading: bool,
    pub deciding: bool,
    pub assigning: bool,
    pub error: Option<String>,
    pub pane: Option<crate::taskpane::TaskPane>,
    pub pane_phase: Option<crate::taskpane::TaskPhase>,
    pub review_open: BTreeSet<usize>,
    pub review_notes_open: bool,
    pub review_history_open: bool,
    pub checks_earlier_open: bool,
}

impl TaskTab {
    pub fn pane(&self, task: &crate::model::Task, reason: Option<&str>) -> crate::taskpane::TaskPane {
        self.pane.unwrap_or_else(|| crate::taskpane::default_tab(task, reason))
    }

    pub fn reason(&self) -> Option<String> {
        self.detail.as_ref().and_then(|d| d.reason()).or_else(|| {
            self.activities.iter().filter(|a| a.kind == "close").filter_map(|a| a.result.as_ref()).rev().find_map(|r| r.get("reason").and_then(Value::as_str)).filter(|r| !r.trim().is_empty()).map(str::to_owned)
        })
    }
}
