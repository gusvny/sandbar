//! The status bar at the foot of the right rail: what sandbar is doing right now (one quiet
//! sentence, a pure function of the state) and the version chip. When the control plane is
//! not all green the same bar carries the health notice instead.

use crate::model::Outcome;
use crate::state::AppState;

/// What is in flight for a project, as the sentence needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Activity {
    /// Open tasks that are running (not waiting for the person).
    pub working: usize,
    /// Open tasks waiting for the person.
    pub waiting: usize,
    /// A session turn is streaming.
    pub session_busy: bool,
}

impl AppState {
    /// What is in flight for a project: its tasks, plus the session shown in the chat and
    /// any of its sessions the server reports as busy.
    pub fn activity(&self, project: &str) -> Activity {
        let mut a = Activity::default();
        for t in self.tasks.get(project).into_iter().flatten() {
            if !t.is_open() {
                continue;
            }
            match t.outcome() {
                Outcome::WaitingForYou => a.waiting += 1,
                Outcome::Working => a.working += 1,
                Outcome::Done | Outcome::Queued | Outcome::Stopped => {}
            }
        }
        a.session_busy = self.chat_key(project).and_then(|k| self.chat.get(&k)).is_some_and(|c| c.streaming) || self.chat.values().any(|c| c.project == project && c.streaming) || self.sessions.get(project).is_some_and(|ss| ss.iter().any(|s| s.busy && !s.ended));
        a
    }
}

/// The sentence for an activity: one whole sentence per case, never composed of parts by
/// the view. Plurals go through `count`.
pub fn activity_sentence(a: Activity) -> String {
    let noun = |n: u64| if n == 1 { "task" } else { "tasks" };
    // What needs the person leads; the rest follows. When nothing waits, the sentence is
    // what sandbar is doing, as it always was.
    match (a.working, a.waiting, a.session_busy) {
        (0, 0, false) => crate::strings::t("status.idle").to_owned(),
        (0, 0, true) => crate::strings::t("status.session").to_owned(),
        (w, 0, false) => crate::strings::tf("status.working", &[("n", &w.to_string()), ("noun", noun(w as u64))]),
        (0, m, false) => crate::strings::tf("status.need_you", &[("n", &m.to_string())]),
        (w, m, false) => crate::strings::tf("status.need_you_running", &[("n", &m.to_string()), ("m", &w.to_string())]),
        (w, 0, true) => crate::strings::tf("status.working_session", &[("n", &w.to_string()), ("noun", noun(w as u64))]),
        (0, m, true) => crate::strings::tf("status.need_you_session", &[("n", &m.to_string())]),
        (w, m, true) => crate::strings::tf("status.need_you_running_session", &[("n", &m.to_string()), ("m", &w.to_string())]),
    }
}

/// The version chip: `dev · 0.2.0` for a development build, `0.2.0` for a release; nothing
/// known yet shows the placeholder rather than a blank.
pub fn version_chip(build: &str, version: &str) -> String {
    let version = version.trim();
    let build = build.trim();
    if version.is_empty() {
        return crate::strings::t("status.unknown_version").to_owned();
    }
    if build.is_empty() || build == "release" {
        version.to_owned()
    } else {
        crate::strings::tf("status.version_build", &[("build", build), ("version", version)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Session, Task};
    use crate::state::ChatState;

    fn task(id: &str, state: &str, closed: bool) -> Task {
        Task { id: id.into(), project: "p".into(), state: state.into(), close_state: closed.then(|| "completed".into()), ..Default::default() }
    }

    #[test]
    fn idle_working_waiting_both_and_session() {
        assert_eq!(activity_sentence(Activity::default()), "Idle");
        assert_eq!(activity_sentence(Activity { session_busy: true, ..Default::default() }), "Chat is working");
        assert_eq!(activity_sentence(Activity { working: 1, ..Default::default() }), "Working on 1 task");
        assert_eq!(activity_sentence(Activity { working: 2, ..Default::default() }), "Working on 2 tasks");
        assert_eq!(activity_sentence(Activity { waiting: 1, ..Default::default() }), "1 need you");
        assert_eq!(activity_sentence(Activity { working: 2, waiting: 1, ..Default::default() }), "1 need you · 2 running");
        assert_eq!(activity_sentence(Activity { working: 1, session_busy: true, ..Default::default() }), "Working on 1 task · chat working");
        assert_eq!(activity_sentence(Activity { waiting: 1, session_busy: true, ..Default::default() }), "1 need you · chat working");
        assert_eq!(activity_sentence(Activity { working: 2, waiting: 1, session_busy: true }), "1 need you · 2 running · chat working");
    }

    #[test]
    fn the_version_chip_names_the_build_kind() {
        assert_eq!(version_chip("dev", "0.2.0"), "dev · 0.2.0");
        assert_eq!(version_chip("release", "0.2.0"), "0.2.0");
        assert_eq!(version_chip("", "0.2.0"), "0.2.0");
        assert_eq!(version_chip("dev", ""), "version unknown");
    }

    #[test]
    fn activity_counts_only_open_tasks_and_live_sessions() {
        let mut s = AppState::default();
        s.tasks.insert("p".into(), vec![task("a", "running", false), task("b", "awaiting_ruling", false), task("c", "running", true), task("d", "", false)]);
        assert_eq!(s.activity("p"), Activity { working: 2, waiting: 1, session_busy: false });
        let session = Session { id: "s1".into(), project: "p".into(), busy: true, ..Default::default() };
        s.sessions.insert("p".into(), vec![session.clone(), Session { ended: true, ..session }]);
        assert_eq!(s.activity("p"), Activity { working: 2, waiting: 1, session_busy: true });
        // Another project's sessions do not count.
        assert_eq!(s.activity("q"), Activity::default());
    }

    #[test]
    fn a_streaming_turn_counts_as_a_busy_session() {
        let mut s = AppState::default();
        s.chat.insert("p".into(), ChatState { streaming: true, ..Default::default() });
        assert!(s.activity("p").session_busy);
    }
}
