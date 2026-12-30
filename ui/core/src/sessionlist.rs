//! The session list of the Chat tab as plain decisions: the title a row shows (a local
//! name, else the first user message in about six words, else what the server previews),
//! when the role is worth showing, and the time label.

use crate::model::Session;
use chrono::{DateTime, Datelike, Local};

/// The first line of a text in at most `n` words, with an ellipsis when more followed.
pub fn words_head(text: &str, n: usize) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let words: Vec<&str> = line.split_whitespace().collect();
    if words.len() <= n {
        line.to_owned()
    } else {
        format!("{}…", words[..n].join(" "))
    }
}

/// The first user message of a session, when the view carries its messages.
fn first_user_message(s: &Session) -> Option<String> {
    s.messages.as_ref()?.iter().find(|m| m.role == "user").map(|m| m.text.clone()).filter(|t| !t.trim().is_empty())
}

/// A row's title: the server's title, else the name kept locally (given here before the
/// server had titles, or set here and refused by an older server), else the first user
/// message in about six words, else the server's preview when it is of a user message,
/// else "Untitled session". While a rename is on its way the server's row already holds
/// the new name (the reducer moves it), so the server's word always wins.
pub fn session_title(s: &Session, local: Option<&str>) -> String {
    if let Some(t) = s.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        return t.to_owned();
    }
    if let Some(t) = local.map(str::trim).filter(|t| !t.is_empty()) {
        return t.to_owned();
    }
    if let Some(m) = first_user_message(s) {
        return words_head(&m, 6);
    }
    match s.preview.as_deref().and_then(|p| p.strip_prefix("user:")) {
        Some(p) if !p.trim().is_empty() => words_head(p, 6),
        _ => crate::strings::t("session.untitled").to_owned(),
    }
}

/// The role shows small on a row only when the project has more than one role.
pub fn show_role(roles: &[String]) -> bool {
    roles.len() > 1
}

/// One row of the sessions list, as the view draws it (every decision made here).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub id: String,
    pub title: String,
    /// The role, when the project has more than one role (else empty).
    pub role: String,
    /// When the session started, as the row says it.
    pub time: String,
    /// A turn is running in it.
    pub busy: bool,
    /// The open session.
    pub on: bool,
    /// The title is being edited inline.
    pub editing: bool,
}

/// What the menu of a session row offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionMenuItem {
    Rename,
    End,
    Delete,
}

/// A live session's menu: Rename and End session. An ended session cannot be renamed,
/// sent to or ended again, so its menu offers only Delete.
pub fn menu_items(ended: bool) -> Vec<SessionMenuItem> {
    if ended {
        vec![SessionMenuItem::Delete]
    } else {
        vec![SessionMenuItem::Rename, SessionMenuItem::End]
    }
}

/// The rows of a project's live sessions, newest first. An ended session leaves the list:
/// the control plane keeps it (listed with `ended`), and the menu of a live row is the
/// only place it could be acted on.
pub fn rows(sessions: &[Session], open_id: Option<&str>, editing: Option<&str>, cfg: &crate::model::UiConfig, roles: &[String]) -> Vec<SessionRow> {
    let show_role = show_role(roles);
    let mut open: Vec<&Session> = sessions.iter().filter(|s| !s.ended).collect();
    open.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    open.into_iter().map(|s| SessionRow {
        id: s.id.clone(),
        title: session_title(s, cfg.titles.get(&s.id).map(String::as_str)),
        role: if show_role { s.role.clone() } else { String::new() },
        time: time_label(&s.created_at),
        busy: s.busy,
        on: open_id == Some(s.id.as_str()),
        editing: editing == Some(s.id.as_str()),
    }).collect()
}

/// When a session started: the clock today, the date before.
pub fn time_label(iso: &str) -> String {
    let Ok(t) = DateTime::parse_from_rfc3339(iso) else { return iso.to_owned() };
    let local = t.with_timezone(&Local);
    if local.date_naive() == Local::now().date_naive() {
        local.format("%H:%M").to_string()
    } else if local.year() == Local::now().year() {
        local.format("%-d %b").to_string()
    } else {
        local.format("%-d %b %Y").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Message;

    fn session(preview: Option<&str>, texts: &[&str]) -> Session {
        Session { preview: preview.map(str::to_owned), messages: Some(texts.iter().enumerate().map(|(i, t)| Message { id: i as i64, role: if i % 2 == 0 { "user".into() } else { "assistant".into() }, text: (*t).into(), ..Default::default() }).collect()), ..Default::default() }
    }

    #[test]
    fn the_title_is_the_servers_then_the_local_name_then_the_message() {
        let s = Session { title: Some("Orca".into()), ..session(None, &["fix the thing"]) };
        assert_eq!(session_title(&s, None), "Orca");
        assert_eq!(session_title(&s, Some("Manta")), "Orca", "the server names it: its word wins");
        assert_eq!(session_title(&Session { title: Some("  ".into()), ..s.clone() }, Some("Manta")), "Manta", "no server title: the local name");
        assert_eq!(session_title(&Session { title: Some("  ".into()), ..s }, None), "fix the thing");
    }

    #[test]
    fn the_title_is_the_local_name_then_the_first_user_message_then_the_preview() {
        let s = session(Some("assistant: pong"), &["Fix the drag on the divider and make it fast please ok", "done"]);
        assert_eq!(session_title(&s, Some("  ")), "Fix the drag on the divider…");
        assert_eq!(session_title(&s, Some("Grip work")), "Grip work");
        assert_eq!(session_title(&session(Some("user: open a task for the rail menu now"), &[]), None), "open a task for the rail…");
        assert_eq!(session_title(&session(Some("assistant: pong"), &[]), None), "Untitled session");
        assert_eq!(session_title(&session(None, &["pong"]), None), "pong");
        assert_eq!(words_head("a\nb", 6), "a");
        assert_eq!(words_head("one two three four five six seven", 6), "one two three four five six…");
    }

    #[test]
    fn rows_list_live_sessions_newest_first_and_drop_ended_ones() {
        let cfg = crate::model::UiConfig { titles: [("s1".to_owned(), "Orca".to_owned())].into_iter().collect(), ..Default::default() };
        let mut ended = session(None, &["old"]);
        ended.id = "old".into();
        ended.ended = true;
        ended.ended_at = Some("2020-01-02T09:05:00Z".into());
        let mut a = session(Some("user: a question"), &[]);
        a.id = "s1".into();
        a.created_at = "2026-01-01T00:00:00Z".into();
        a.busy = true;
        let mut b = session(None, &["second"]);
        b.id = "s2".into();
        b.role = "developer".into();
        b.created_at = "2026-01-02T00:00:00Z".into();
        let rs = rows(&[ended, a, b.clone()], Some("s2"), Some("s1"), &cfg, &["developer".into()]);
        assert_eq!(rs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["s2", "s1"], "newest open first; the ended one is gone");
        assert_eq!(rs[1].title, "Orca", "the local name wins over the server's absence of one");
        assert!(rs[1].busy && rs[1].editing && !rs[1].on);
        assert!(rs[0].on && !rs[0].busy);
        assert_eq!(rs[0].role, "", "one role: not shown");
        assert_eq!(rows(&[b], None, None, &cfg, &["developer".into(), "reviewer".into()])[0].role, "developer");
        let many: Vec<Session> = (0..9).map(|i| { let mut e = session(None, &["x"]); e.id = format!("e{i}"); e.ended = true; e.ended_at = Some(format!("2020-01-{:02}T00:00:00Z", i + 1)); e }).collect();
        assert!(rows(&many, None, None, &cfg, &[]).is_empty(), "an all-ended list is empty");
    }

    #[test]
    fn the_menu_offers_rename_and_end_for_a_live_session_and_only_delete_for_an_ended_one() {
        assert_eq!(menu_items(false), vec![SessionMenuItem::Rename, SessionMenuItem::End]);
        assert_eq!(menu_items(true), vec![SessionMenuItem::Delete], "an ended session is not renamed, sent to or ended again");
    }

    #[test]
    fn the_role_shows_only_with_several_roles_and_the_time_follows_the_day() {
        assert!(!show_role(&["developer".into()]));
        assert!(show_role(&["developer".into(), "reviewer".into()]));
        assert_eq!(time_label("not a date"), "not a date");
        let today = chrono::Local::now().format("%Y-%m-%dT09:05:00%:z").to_string();
        assert_eq!(time_label(&today), "09:05");
        assert_eq!(time_label("2020-01-02T09:05:00Z").len() > 6, true);
    }
}
