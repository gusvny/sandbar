use crate::model::Outcome;
use crate::state::{AppState, Quit};
use crate::strings;

pub const NAMES: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InFlight {
    pub tasks: Vec<String>,
    pub sessions: Vec<String>,
}

impl InFlight {
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty() && self.sessions.is_empty()
    }
}

pub fn in_flight(state: &AppState) -> InFlight {
    let mut tasks = Vec::new();
    for rows in state.tasks.values() {
        for t in rows {
            if !t.is_open() || t.outcome() != Outcome::Working {
                continue;
            }
            let title = if t.title.trim().is_empty() { t.id.as_str() } else { t.title.trim() };
            tasks.push(strings::tf("quit.task", &[("title", title), ("id", &t.id)]));
        }
    }
    let mut sessions: Vec<(String, String)> = Vec::new();
    for rows in state.sessions.values() {
        for s in rows {
            if s.ended || !s.busy || sessions.iter().any(|(id, _)| *id == s.id) {
                continue;
            }
            sessions.push((s.id.clone(), title_of(s.title.as_deref())));
        }
    }
    for chat in state.chat.values() {
        if !chat.streaming {
            continue;
        }
        let Some(id) = chat.session_id.clone() else { continue };
        if sessions.iter().any(|(seen, _)| *seen == id) {
            continue;
        }
        let title = state.sessions.values().flatten().find(|s| s.id == id).map(|s| title_of(s.title.as_deref())).unwrap_or_else(|| strings::t("session.untitled").to_owned());
        sessions.push((id, title));
    }
    InFlight { tasks, sessions: sessions.into_iter().map(|(_, title)| title).collect() }
}

fn title_of(title: Option<&str>) -> String {
    match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.to_owned(),
        None => strings::t("session.untitled").to_owned(),
    }
}

pub fn names(all: &[String]) -> String {
    let shown = all.iter().take(NAMES).cloned().collect::<Vec<_>>().join(" · ");
    match all.len().saturating_sub(NAMES) {
        0 => shown,
        rest => format!("{shown} · {}", strings::tf("quit.more", &[("n", &rest.to_string())])),
    }
}

pub fn line(state: &AppState) -> String {
    let f = in_flight(state);
    let tasks = strings::count("n.tasks", f.tasks.len() as u64, "task", "tasks");
    let sessions = strings::count("n.sessions", f.sessions.len() as u64, "session", "sessions");
    match (f.tasks.is_empty(), f.sessions.is_empty()) {
        (true, true) => String::new(),
        (false, true) => strings::tf("quit.in_flight_tasks", &[("tasks", &tasks), ("names", &names(&f.tasks))]),
        (true, false) => strings::tf("quit.in_flight_sessions", &[("sessions", &sessions), ("names", &names(&f.sessions))]),
        (false, false) => strings::tf("quit.in_flight_both", &[("tasks", &tasks), ("task_names", &names(&f.tasks)), ("sessions", &sessions), ("session_names", &names(&f.sessions))]),
    }
}

pub fn dismissed(state: &mut AppState) {
    if state.quit == Quit::Asking {
        state.quit = Quit::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Session, Task};

    fn task(id: &str, title: &str, state: &str) -> Task {
        Task { id: id.into(), project: "p".into(), title: title.into(), state: state.into(), ..Default::default() }
    }

    fn session(id: &str, title: Option<&str>, busy: bool) -> Session {
        Session { id: id.into(), project: "p".into(), title: title.map(str::to_owned), busy, ..Default::default() }
    }

    fn state_with(tasks: Vec<Task>, sessions: Vec<Session>) -> AppState {
        let mut s = AppState::default();
        s.tasks.insert("p".into(), tasks);
        s.sessions.insert("p".into(), sessions);
        s
    }

    #[test]
    fn nothing_running_asks_nothing() {
        let mut s = state_with(vec![task("t1", "Wait for me", "awaiting_ruling"), task("t2", "Done", "running")], vec![session("s1", Some("Orca"), false)]);
        s.tasks.get_mut("p").unwrap()[1].close_state = Some("completed".into());
        assert!(in_flight(&s).is_empty());
        assert_eq!(line(&s), "");
    }

    #[test]
    fn the_line_names_the_running_rounds_and_the_turns_in_flight() {
        let s = state_with(vec![task("t-running", "Sort the rail", "running"), task("t-waiting", "Wait for me", "awaiting_ruling")], vec![session("s-orca", Some("Orca"), true), session("s-idle", Some("Fin"), false)]);
        assert_eq!(in_flight(&s).tasks, vec!["Sort the rail · t-running".to_owned()]);
        assert_eq!(in_flight(&s).sessions, vec!["Orca".to_owned()]);
        let line = line(&s);
        assert!(line.contains("1 task"), "{line}");
        assert!(line.contains("Sort the rail · t-running"), "{line}");
        assert!(line.contains("1 session"), "{line}");
        assert!(line.contains("Orca"), "{line}");
        assert!(!line.contains("Wait for me"), "{line}");
        assert!(!line.contains("Fin"), "{line}");
    }

    #[test]
    fn a_turn_this_window_is_streaming_is_in_flight_before_the_session_row_says_busy() {
        let mut s = state_with(vec![], vec![session("s-orca", Some("Orca"), false)]);
        s.chat.insert("p:s-orca".into(), crate::state::ChatState { project: "p".into(), session_id: Some("s-orca".into()), streaming: true, ..Default::default() });
        assert_eq!(in_flight(&s).sessions, vec!["Orca".to_owned()]);
        assert!(line(&s).contains("1 session"), "{}", line(&s));
    }

    #[test]
    fn a_long_list_of_tasks_says_how_many_it_leaves_out() {
        let tasks = (0..5).map(|i| task(&format!("t{i}"), &format!("Task {i}"), "running")).collect();
        let s = state_with(tasks, vec![]);
        let line = line(&s);
        assert!(line.contains("5 tasks"), "{line}");
        assert!(line.contains("Task 2 · t2") && !line.contains("Task 3"), "{line}");
        assert!(line.contains("and 2 more"), "{line}");
    }
}
