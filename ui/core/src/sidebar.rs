//! The session sidebar on the left of the chat pane, as plain decisions: which rows, in
//! what order, with which kind; the letter of an ordinary row's icon; the name cut to
//! the width; how wide the sidebar may be dragged and when a drag counts as a change
//! worth saving.

use std::collections::BTreeMap;

use crate::bot;
use crate::botlook::Look;
use crate::model::{Bot, Session, Task, UiConfig};
use crate::sessionlist::{self, SessionRow};

/// What a session is: the server's `kind` on the session row (`bot` is a bot's console,
/// `super` the project's super agent). Anything missing or unknown is an ordinary session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Ordinary,
    /// The project's super agent: at most one per project, pinned above the others.
    Super,
    Bot,
}

impl Kind {
    /// The kind from the server's field; `None` and unknown values are ordinary.
    pub fn parse(value: Option<&str>) -> Kind {
        match value {
            Some("super") => Kind::Super,
            Some("bot") => Kind::Bot,
            _ => Kind::Ordinary,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Kind::Ordinary => "session",
            Kind::Super => "super",
            Kind::Bot => "bot",
        }
    }
}

/// One row of the sidebar, as the view draws it (every decision made here).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarRow {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    /// The letter of the icon (empty when the name has no letter to show).
    pub letter: String,
    pub busy: bool,
    pub on: bool,
    pub editing: bool,
    /// A bot's tasks that wait for the person, for its row's count. Zero for every other
    /// kind.
    pub waiting: usize,
    pub bot_running: usize,
    pub bot_queued: usize,
    pub queue_tip: Option<String>,
    /// A bot's own status word, where a person's row shows the busy dot. `None` for every
    /// other kind.
    pub bot_status: Option<bot::Status>,
    pub goal: String,
    pub work: Option<bot::WorkBadge>,
    pub look: Option<Look>,
}

/// The first letter of a name, uppercased, skipping spaces, digits and punctuation so
/// that "…later" shows L; an emoji-only or empty name shows nothing.
pub fn icon_letter(name: &str) -> String {
    let trimmed = name.trim_start_matches(|c: char| !c.is_alphabetic());
    match trimmed.chars().next() {
        Some(c) => c.to_uppercase().collect(),
        None => String::new(),
    }
}

/// What a row spends on everything but the name: the list's padding (12), the row's
/// (16), the icon (26), the gap (9) and the room left for the busy dot and the "⋯"
/// menu that sit over the row's end (24).
pub const CHROME_PX: f32 = 12.0 + 16.0 + 26.0 + 9.0 + 24.0;
/// An average character of the UI font at 13 px (measured on the sea-animal names).
pub const EM_PX: f32 = 6.9;
pub const BRANCH_CHROME_PX: f32 = 12.0 + 16.0;
pub const BRANCH_EM_PX: f32 = 6.6;

/// The name as a row shows it: one line, cut with an ellipsis when the sidebar is too
/// narrow for it. `width_px` is the sidebar's width; the icon, the padding and the
/// menu leave about `EM_PX` px per character. A name that fits is returned as it is.
pub fn fit_title(name: &str, width_px: f32) -> String {
    cut_to_room(name, width_px, CHROME_PX, EM_PX)
}

pub fn fit_branch(line: &str, width_px: f32) -> String {
    let room = room_chars(width_px, BRANCH_CHROME_PX, BRANCH_EM_PX);
    if room == 0 || line.chars().count() <= room {
        return line.to_owned();
    }
    let Some((branch, lead)) = line.rsplit_once(' ') else { return cut_to_room(line, width_px, BRANCH_CHROME_PX, BRANCH_EM_PX) };
    if !lead.starts_with('+') {
        return cut_to_room(line, width_px, BRANCH_CHROME_PX, BRANCH_EM_PX);
    }
    let keep = room.saturating_sub(lead.chars().count() + 2);
    let branch: String = branch.chars().take(keep).collect();
    let branch = branch.trim_end();
    if branch.is_empty() {
        return lead.to_owned();
    }
    format!("{branch}… {lead}")
}

pub fn fit_goal(goal: &str, width_px: f32) -> String {
    cut_to_room(goal, width_px, BRANCH_CHROME_PX, BRANCH_EM_PX)
}

pub fn card_line(branch: &str, running: Option<usize>, queued: Option<usize>, width_px: f32) -> String {
    let mut parts = vec![branch.to_owned()];
    if let Some(n) = running {
        parts.push(crate::strings::tf("bot.row.running", &[("n", &n.to_string())]));
    }
    if let Some(n) = queued {
        parts.push(crate::strings::tf("bot.row.queued", &[("n", &n.to_string())]));
    }
    let line = parts.join(" · ");
    let room = room_chars(width_px, BRANCH_CHROME_PX, BRANCH_EM_PX);
    if room == 0 || line.chars().count() <= room {
        return line;
    }
    if parts.len() == 1 {
        return fit_branch(branch, width_px);
    }
    let rest = format!(" · {}", parts[1..].join(" · "));
    let keep = room.saturating_sub(rest.chars().count() + 1);
    let (name, lead) = match branch.rsplit_once(' ') {
        Some((name, lead)) if lead.starts_with('+') => (name, Some(lead)),
        _ => (branch, None),
    };
    let name_room = keep.saturating_sub(lead.map_or(0, |l| l.chars().count() + 1));
    let cut: String = name.chars().take(name_room).collect();
    let cut = cut.trim_end();
    if cut.is_empty() {
        return parts[1..].join(" · ");
    }
    let mut out = format!("{cut}…");
    if let Some(lead) = lead.filter(|_| !cut.is_empty()) {
        out.push(' ');
        out.push_str(lead);
    }
    out.push_str(&rest);
    out
}

fn room_chars(width_px: f32, chrome_px: f32, em_px: f32) -> usize {
    ((width_px - chrome_px).max(0.0) / em_px).floor() as usize
}

fn cut_to_room(text: &str, width_px: f32, chrome_px: f32, em_px: f32) -> String {
    let room = room_chars(width_px, chrome_px, em_px);
    let count = text.chars().count();
    if count <= room || room == 0 {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(room.saturating_sub(1)).collect();
    if cut.ends_with(' ') {
        cut.pop();
    }
    cut.push('…');
    cut
}

/// The rows of a project's sessions for the sidebar: the super agent first when there is
/// one, then the bots, then the open sessions newest first; a person's ended session leaves
/// the list (as the dropdown does), a bot's stays and says `ended`. Everything else about a
/// row comes from the shared session list.
pub fn rows(sessions: &[Session], open_id: Option<&str>, editing: Option<&str>, cfg: &UiConfig, tasks: &[Task], bots: &[Bot], looks: &BTreeMap<String, Look>) -> Vec<SidebarRow> {
    // A person's ended session leaves the list; a bot's stays, saying `ended`, because a
    // bot is a session and its last state is worth one word (its tasks may still be open).
    let live: Vec<Session> = sessions.iter().filter(|s| !s.ended).cloned().collect();
    let base = sessionlist::rows(&live, open_id, editing, cfg, &[]);
    let work_of = |id: &str| bots.iter().find(|b| b.id == id).and_then(|b| bot::work_badge(&b.name, b.work.as_ref()));
    let mut out: Vec<SidebarRow> = base
        .into_iter()
        .map(|r: SessionRow| {
            let session = sessions.iter().find(|s| s.id == r.id);
            let kind = session.map(Session::kind).unwrap_or_default();
            let (title, waiting, bot_status, goal, bot_running, bot_queued, queue_tip) = match (kind, session.and_then(|s| bot::session_of(s, tasks))) {
                (Kind::Bot, Some(b)) => (b.name.clone(), b.waiting, Some(b.status), b.goal, b.running, b.queued, bot::queue_tip(&b.name, tasks)),
                _ => (r.title, 0, None, String::new(), 0, 0, None),
            };
            let work = if kind == Kind::Bot { work_of(&r.id) } else { None };
            let look = if kind == Kind::Bot { looks.get(&title).copied() } else { None };
            SidebarRow { kind, waiting, bot_running, bot_queued, queue_tip, bot_status, goal, work, look, letter: icon_letter(&title), id: r.id, title, busy: r.busy, on: r.on, editing: r.editing }
        })
        .collect();
    // An ended bot has no live row above; it is still the bot's session, and its row says
    // `ended` rather than vanishing.
    for s in sessions.iter().filter(|s| s.ended && s.kind() == Kind::Bot && !s.reopened()) {
        if out.iter().any(|r| r.id == s.id) {
            continue;
        }
        let Some(b) = bot::session_of(s, tasks) else { continue };
        let queue_tip = bot::queue_tip(&b.name, tasks);
        let look = looks.get(&b.name).copied();
        out.push(SidebarRow {
            letter: icon_letter(&b.name),
            title: b.name,
            waiting: b.waiting,
            bot_running: b.running,
            bot_queued: b.queued,
            queue_tip,
            busy: false,
            on: open_id == Some(s.id.as_str()),
            editing: editing == Some(s.id.as_str()),
            bot_status: Some(b.status),
            goal: b.goal,
            work: work_of(&s.id),
            look,
            kind: Kind::Bot,
            id: s.id.clone(),
        });
    }
    // Stable: the super agent first, then the bots, then the ordinary rows in the list's
    // order (each group keeps the newest-first order the list gave it).
    out.sort_by_key(|r| match r.kind {
        Kind::Super => 0,
        Kind::Bot => 1,
        Kind::Ordinary => 2,
    });
    out
}

// ---- width ------------------------------------------------------------------

/// The sidebar's width when the person never moved its edge.
pub const DEFAULT_WIDTH: f32 = 150.0;

/// The narrowest the sidebar can be: an icon and a few letters still read.
pub const MIN_WIDTH: f32 = 120.0;

/// The widest the sidebar can be: the chat keeps a usable minimum.
pub const MIN_CHAT_WIDTH: f32 = 480.0;

/// The most the sidebar takes even on a huge window.
pub const MAX_WIDTH: f32 = 480.0;

/// The width a drag asks for, kept within the limits: never under the minimum, never so
/// wide that the chat is narrower than its minimum (the window width limits that, and the
/// maximum applies when the window is huge). A window too narrow to hold both still gets
/// the minimum.
pub fn clamp_width(requested: f32, window_width: f32) -> f32 {
    let max = (window_width - MIN_CHAT_WIDTH).max(MIN_WIDTH).min(MAX_WIDTH);
    if requested.is_nan() {
        return DEFAULT_WIDTH.min(max);
    }
    requested.clamp(MIN_WIDTH, max)
}

/// The width while the edge is dragged: the mouse moved `x - x0` px since the press, so
/// the sidebar (on the left) grows by the same amount.
pub fn dragged_width(press_x: f32, width_at_press: f32, mouse_x: f32) -> f32 {
    width_at_press + (mouse_x - press_x)
}

/// Whether a drag moved the edge enough to be remembered: a pixel or more.
pub fn should_save(before: f32, after: f32) -> bool {
    (after - before).abs() >= 1.0
}

/// The row a step of the keyboard lands on: `delta` rows away, wrapping at both ends;
/// `None` starts on the first row going down and the last going up.
pub fn moved_selection(ids: &[String], current: Option<&str>, delta: i32) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let n = ids.len() as i32;
    let i = match current.and_then(|c| ids.iter().position(|id| id == c)) {
        Some(i) => (i as i32 + delta).rem_euclid(n) as usize,
        None if delta < 0 => (n - 1) as usize,
        None => 0,
    };
    Some(ids[i].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Message;

    fn session(id: &str, title: &str, created: &str) -> Session {
        Session { id: id.into(), title: Some(title.into()), created_at: created.into(), messages: Some(vec![Message { role: "user".into(), text: "x".into(), ..Default::default() }]), ..Default::default() }
    }

    #[test]
    fn ordinary_sessions_only_keep_the_list_order() {
        let ss = [session("a", "Orca", "2026-01-01T00:00:00Z"), session("b", "Manta", "2026-01-02T00:00:00Z"), session("c", "Narwhal", "2026-01-03T00:00:00Z")];
        let rs = rows(&ss, Some("b"), None, &UiConfig::default(), &[], &[], &Default::default());
        assert_eq!(rs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["c", "b", "a"], "newest open first");
        assert!(rs.iter().all(|r| r.kind == Kind::Ordinary));
        assert!(rs[1].on && !rs[0].on);
        assert_eq!(rs[0].letter, "N");
    }

    #[test]
    fn a_super_agent_is_pinned_first_and_marked() {
        let ss = [session("a", "Orca", "2026-01-01T00:00:00Z"), session("s", "Harbourmaster", "2026-01-01T00:00:00Z"), session("b", "Manta", "2026-01-02T00:00:00Z")];
        let mut ss = ss;
        ss[1].kind = Some("super".into());
        let rs = rows(&ss, Some("a"), Some("s"), &UiConfig::default(), &[], &[], &Default::default());
        assert_eq!(rs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["s", "b", "a"]);
        assert_eq!(rs[0].kind, Kind::Super);
        assert!(rs[0].editing);
        assert_eq!(rs[0].letter, "H", "the letter is still decided, the view draws the mark instead");
        // An ended session leaves the list, whatever its kind.
        let mut e = session("e", "Beluga", "2025-01-01T00:00:00Z");
        e.ended = true;
        e.ended_at = Some("2025-01-02T00:00:00Z".into());
        let rs = rows(&[e, ss[1].clone(), ss[2].clone()], None, None, &UiConfig::default(), &[], &[], &Default::default());
        assert_eq!(rs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["s", "b"]);
    }

    #[test]
    fn an_unknown_or_missing_kind_is_ordinary_and_a_bot_is_its_own_kind() {
        assert_eq!(Kind::parse(None), Kind::Ordinary);
        assert_eq!(Kind::parse(Some("session")), Kind::Ordinary);
        assert_eq!(Kind::parse(Some("SUPER")), Kind::Ordinary, "case matters: unknown is ordinary");
        assert_eq!(Kind::parse(Some("agent-v2")), Kind::Ordinary);
        assert_eq!(Kind::parse(Some("super")), Kind::Super);
        assert_eq!(Kind::parse(Some("bot")), Kind::Bot, "a bot's session is its own kind, on the same field");
        let mut s = session("x", "Kraken", "2026-01-01T00:00:00Z");
        s.kind = Some("robot".into());
        assert_eq!(rows(&[s], None, None, &UiConfig::default(), &[], &[], &Default::default())[0].kind, Kind::Ordinary);
    }

    #[test]
    fn only_a_bot_row_counts_the_tasks_that_wait_for_it() {
        let mut bot = session("b", "nightwatch", "2026-01-02T00:00:00Z");
        bot.kind = Some("bot".into());
        bot.bot_name = Some("nightwatch".into());
        let person = session("p", "Orca", "2026-01-01T00:00:00Z");
        let owned = |id: &str, owner: Option<&str>, state: &str| Task { id: id.into(), owner: owner.map(str::to_owned), state: state.into(), ..Default::default() };
        let tasks = vec![owned("t1", Some("nightwatch"), "awaiting_ruling"), owned("t2", Some("nightwatch"), "running"), owned("t3", None, "awaiting_ruling")];
        let rs = rows(&[bot.clone(), person], None, None, &UiConfig::default(), &tasks, &[], &Default::default());
        let bot_row = rs.iter().find(|r| r.id == "b").unwrap();
        let person_row = rs.iter().find(|r| r.id == "p").unwrap();
        assert_eq!(bot_row.waiting, 1, "a bot's waiting count is the tasks it owns that wait");
        assert_eq!(bot_row.title, "nightwatch", "the row shows the bot's name, not its session title");
        assert_eq!(person_row.waiting, 0, "a person's row has no count, even with a waiting task of their own");
        let mut super_ = session("s", "Harbourmaster", "2026-01-03T00:00:00Z");
        super_.kind = Some("super".into());
        assert_eq!(rows(&[super_], None, None, &UiConfig::default(), &tasks, &[], &Default::default())[0].waiting, 0);
    }

    #[test]
    fn a_bot_row_carries_what_runs_and_what_queues_and_its_queue_card() {
        let mut bot = session("b", "nightwatch", "2026-01-02T00:00:00Z");
        bot.kind = Some("bot".into());
        bot.bot_name = Some("nightwatch".into());
        let slot = |id: &str, place: i64| {
            let mut t: Task = serde_json::from_value(serde_json::json!({
                "id": id, "project": "p", "title": format!("task {id}"), "state": "queued", "owner": "nightwatch",
            }))
            .unwrap();
            t.slot = Some(crate::model::Slot { waiting: true, reason: "queued".into(), running: Some(1), max: Some(1), place: Some(place), since: Some("2026-12-08T20:14:00Z".into()), fronted: None });
            t
        };
        let running = Task { id: "run".into(), project: "p".into(), owner: Some("nightwatch".into()), state: "running".into(), ..Default::default() };
        let rs = rows(&[bot.clone()], None, None, &UiConfig::default(), &[running, slot("q-2", 2), slot("q-1", 1)], &[], &Default::default());
        assert_eq!((rs[0].bot_running, rs[0].bot_queued), (1, 2), "one running, two queued");
        let tip = rs[0].queue_tip.as_deref().expect("the row carries its queue card");
        assert!(tip.contains("task q-1") && tip.contains("task q-2"), "{tip}");
        assert!(tip.find("task q-1") < tip.find("task q-2"), "in the order they will start: {tip}");
        assert_eq!(rs[0].bot_status, Some(bot::Status::Working), "a queued task does not make the bot idle while one runs");
        assert_eq!(rows(&[bot], None, None, &UiConfig::default(), &[], &[], &Default::default())[0].queue_tip, None, "nothing queued, no card");
    }

    #[test]
    fn a_bot_row_says_its_own_status_and_a_person_row_does_not() {
        let mut bot = session("b", "nightwatch", "2026-01-02T00:00:00Z");
        bot.kind = Some("bot".into());
        bot.bot_name = Some("nightwatch".into());
        let person = session("p", "Orca", "2026-01-01T00:00:00Z");
        let rs = rows(&[bot.clone(), person.clone()], None, None, &UiConfig::default(), &[], &[], &Default::default());
        assert_eq!(rs.iter().find(|r| r.id == "b").unwrap().bot_status, Some(bot::Status::Idle));
        assert_eq!(rs.iter().find(|r| r.id == "p").unwrap().bot_status, None, "a person's row has the busy dot, not a word");

        // A task of the bot's that works makes it working, even with no turn running.
        let task = Task { id: "t1".into(), owner: Some("nightwatch".into()), state: "running".into(), ..Default::default() };
        let rs = rows(&[bot.clone()], None, None, &UiConfig::default(), &[task], &[], &Default::default());
        assert_eq!(rs[0].bot_status, Some(bot::Status::Working));

        // Bots sit after the super agent and above the ordinary rows.
        let mut super_ = session("s", "Harbourmaster", "2026-01-03T00:00:00Z");
        super_.kind = Some("super".into());
        let rs = rows(&[person, bot, super_], None, None, &UiConfig::default(), &[], &[], &Default::default());
        assert_eq!(rs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["s", "b", "p"]);
    }

    #[test]
    fn a_bot_row_carries_the_work_badge_its_bot_row_names() {
        let mut bot = session("b", "nightwatch", "2026-01-02T00:00:00Z");
        bot.kind = Some("bot".into());
        bot.bot_name = Some("nightwatch".into());
        let work = crate::model::BotWork {
            repos: vec![crate::model::BotRepoWork { repo: "app".into(), ahead: 2, behind: 0 }],
            uncommitted: 0,
            uncommitted_task: None,
            tasks: Vec::new(),
            as_of: "2026-12-08T09:05:00Z".into(),
        };
        let bots = vec![crate::model::Bot { id: "b".into(), name: "nightwatch".into(), work: Some(work), ..Default::default() }];
        let rs = rows(&[bot.clone()], None, None, &UiConfig::default(), &[], &bots, &Default::default());
        assert_eq!(rs[0].work.as_ref().map(|w| w.total), Some(2));
        assert!(rows(&[bot], None, None, &UiConfig::default(), &[], &[], &Default::default())[0].work.is_none(), "a server that sends no work shows no badge");
    }

    #[test]
    fn a_bot_row_wears_the_look_the_caller_hands_down_and_a_person_row_none() {
        let bot = |id: &str, name: &str| {
            let mut s = session(id, name, "2026-01-02T00:00:00Z");
            s.kind = Some("bot".into());
            s.bot_name = Some(name.into());
            s
        };
        let person = session("p", "Orca", "2026-01-01T00:00:00Z");
        let tasks = vec![Task { id: "t1".into(), owner: Some("Cod".into()), state: "running".into(), ..Default::default() }];
        let looks = crate::botlook::assign(["Otter", "nightwatch", "Cod"]);
        let rs = rows(&[bot("a", "Otter"), person, bot("b", "nightwatch"), bot("c", "Beluga")], None, None, &UiConfig::default(), &tasks, &[], &looks);
        let look_of = |id: &str| rs.iter().find(|r| r.id == id).expect("the row").look;
        assert_eq!(look_of("p"), None, "a person's row has no look");
        assert_eq!(look_of("a"), Some(looks["Otter"]), "a bot's row wears the look the project's one map gives it");
        assert_eq!(look_of("b"), Some(looks["nightwatch"]));
        assert_ne!(look_of("a"), look_of("b"), "two bots of a project never share a look");
        assert_eq!(look_of("c"), None, "a bot the map does not name carries no look: the view falls back to the look of its name");
        let alone = rows(&[bot("a", "Otter")], None, None, &UiConfig::default(), &[], &[], &Default::default());
        assert_eq!(alone[0].look, None, "with no map handed down, no row claims a look");
    }

    #[test]
    fn an_ended_bot_stays_with_its_word_and_an_ended_person_does_not() {
        let mut bot = session("b", "nightwatch", "2026-01-02T00:00:00Z");
        bot.kind = Some("bot".into());
        bot.bot_name = Some("nightwatch".into());
        bot.ended = true;
        bot.ended_at = Some("2026-01-03T00:00:00Z".into());
        let mut person = session("p", "Orca", "2026-01-01T00:00:00Z");
        person.ended = true;
        person.ended_at = Some("2026-01-03T00:00:00Z".into());
        let rs = rows(&[bot, person], None, None, &UiConfig::default(), &[], &[], &Default::default());
        assert_eq!(rs.len(), 1, "the person's ended session left; the bot's did not");
        assert_eq!(rs[0].id, "b");
        assert_eq!(rs[0].bot_status, Some(bot::Status::Ended));
    }

    fn a_bot(id: &str, name: &str, created: &str) -> Session {
        let mut s = session(id, name, created);
        s.kind = Some("bot".into());
        s.bot_name = Some(name.into());
        s
    }

    #[test]
    fn a_bot_session_ended_by_reopening_leaves_the_sidebar_and_an_ended_bot_with_no_successor_stays() {
        let reopened = |id: &str, name: &str, created: &str, as_id: &str| {
            serde_json::from_value(serde_json::json!({
                "id": id, "created_at": created, "title": name, "kind": "bot", "bot_name": name,
                "ended": true, "ended_at": "2026-01-05T00:00:00Z", "ended_reason": "reopened", "reopened_as": as_id,
            }))
            .unwrap()
        };
        let mut ended = a_bot("e", "otter", "2026-01-02T00:00:00Z");
        ended.ended = true;
        ended.ended_at = Some("2026-01-03T00:00:00Z".into());
        let conch = a_bot("c3", "Conch", "2026-01-03T00:00:00Z");
        let cod = a_bot("k2", "Cod", "2026-01-04T00:00:00Z");
        let person = session("p", "Orca", "2026-01-01T00:00:00Z");
        let ss = [reopened("c1", "Conch", "2026-01-01T00:00:00Z", "c2"), reopened("c2", "Conch", "2026-01-02T00:00:00Z", "c3"), conch, reopened("k1", "Cod", "2026-01-03T00:00:00Z", "k2"), cod, ended, person];
        let rs = rows(&ss, None, None, &UiConfig::default(), &[], &[], &Default::default());
        assert_eq!(rs.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["k2", "c3", "e", "p"], "every session a reopen closed leaves the sidebar: its successor is already the bot's live row");
        assert_eq!(rs.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), vec!["Cod", "Conch", "otter", "Orca"], "one row per bot, however many sessions a reopen closed before the live one");
        let word = |id: &str| rs.iter().find(|r| r.id == id).and_then(|r| r.bot_status).map(|s| crate::strings::t(s.word()).to_owned());
        assert_eq!(word("k2").as_deref(), Some("idle"), "the successor is the bot's live row");
        assert_eq!(word("c3").as_deref(), Some("idle"));
        assert_eq!(word("e").as_deref(), Some("ended"), "a session a person ended, which no reopen succeeded, stays listed and says ended");
    }

    #[test]
    fn a_bot_row_carries_its_goal_and_a_person_row_does_not() {
        let mut bot = session("b", "nightwatch", "2026-01-02T00:00:00Z");
        bot.kind = Some("bot".into());
        bot.bot_name = Some("nightwatch".into());
        bot.bot_goal = Some("  keep the suite green  ".into());
        let mut quiet = session("q", "watcher", "2026-01-03T00:00:00Z");
        quiet.kind = Some("bot".into());
        quiet.bot_name = Some("watcher".into());
        let person = session("p", "Orca", "2026-01-01T00:00:00Z");
        let rs = rows(&[bot, quiet, person], None, None, &UiConfig::default(), &[], &[], &Default::default());
        let bot_row = rs.iter().find(|r| r.id == "b").unwrap();
        assert_eq!(bot_row.goal, "keep the suite green", "the bot's own words, trimmed");
        let quiet_row = rs.iter().find(|r| r.id == "q").unwrap();
        assert_eq!(quiet_row.goal, "", "a bot without a goal carries none");
        let person_row = rs.iter().find(|r| r.id == "p").unwrap();
        assert_eq!(person_row.goal, "", "a person's row has no goal");
    }

    #[test]
    fn a_goal_line_is_cut_with_an_ellipsis_to_the_rows_width() {
        let goal = "Get the phone app's timing-only mode working";
        assert_eq!(fit_goal(goal, 400.0), goal, "a wide sidebar draws the whole line");
        assert_eq!(fit_goal(goal, 150.0), "Get the phone app…", "the default width truncates rather than wraps");
        assert_eq!(fit_goal(goal, 120.0), "Get the phon…", "the minimum width cuts it shorter");
        assert_eq!(fit_goal("", 150.0), "", "no goal, no line");
        assert_eq!(fit_goal(goal, 10.0), goal, "a width too small to cut leaves the line alone");
    }

    #[test]
    fn the_letter_skips_non_letters_and_falls_back_to_nothing() {
        assert_eq!(icon_letter("Orca"), "O");
        assert_eq!(icon_letter(" manta ray"), "M");
        assert_eq!(icon_letter("…later"), "L");
        assert_eq!(icon_letter("123 fish"), "F");
        assert_eq!(icon_letter("--"), "");
        assert_eq!(icon_letter(""), "");
        assert_eq!(icon_letter("🌊 wave"), "W", "an emoji is not a letter");
        assert_eq!(icon_letter("ñandu"), "Ñ");
    }

    #[test]
    fn a_long_name_is_cut_with_an_ellipsis_to_the_width() {
        assert_eq!(fit_title("Orca", 150.0), "Orca");
        assert_eq!(fit_title("Harbourmaster", 150.0), "Harbourm…", "13 characters do not fit in the default width (room for 9)");
        assert_eq!(fit_title("Harbourmaster", 180.0), "Harbourmaster", "it fits at 180");
        assert_eq!(fit_title("Harbourmaster", 120.0), "Har…", "cut at the minimum width (room for 4)");
        assert_eq!(fit_title("A very long session name indeed", 400.0), "A very long session name indeed");
        assert_eq!(fit_title("Kraken ", 120.0), "Kra…", "no space before the ellipsis: Kraken␠ cut at 4 is Kra + …");
        assert_eq!(fit_title("Orca", 10.0), "Orca", "a width too small to cut leaves the name alone");
        assert_eq!(fit_title("日本語のタイトル", 120.0), "日本語…", "by characters, not bytes");
    }

    #[test]
    fn the_card_line_keeps_the_lead_and_the_counts_and_cuts_the_branch_name() {
        assert_eq!(card_line("bot/nightwatch +8", Some(1), Some(2), 400.0), "bot/nightwatch +8 · 1 running · 2 queued", "a wide sidebar draws the whole line");
        assert_eq!(card_line("bot/watcher", None, None, 150.0), "bot/watcher", "no counts, the branch alone");
        assert_eq!(card_line("bot/quickdev-runner", None, None, 120.0), "bot/quickdev…", "no counts, the branch alone");
        assert_eq!(card_line("bot/quickdev-runner", None, None, 150.0), "bot/quickdev-runn…", "no counts, the branch alone");
        assert_eq!(card_line("bot/nightwatch +8", None, None, 120.0), "bot/night… +8", "no counts: the lead survives the cut, as the branch line always has");
        assert_eq!(card_line("bot/nightwatch +8", None, None, 150.0), "bot/nightwatch +8", "a lead with no counts fits the default width");
        assert_eq!(card_line("bot/quickdev-runner +8", None, None, 150.0), "bot/quickdev-r… +8", "no counts, the lead kept and no separator after it");
        for w in [220.0, 400.0] {
            let fit = card_line("bot/nightwatch +8", Some(1), Some(2), w);
            assert!(fit.ends_with("+8 · 1 running · 2 queued"), "the lead and both counts survive every width that can hold them ({w}): {fit:?}");
            assert!(fit.contains('…') || fit.starts_with("bot/nightwatch"), "the branch's name is what gives: {fit:?}");
        }
        for w in [120.0, 150.0, 180.0] {
            let fit = card_line("bot/nightwatch +8", Some(1), Some(2), w);
            assert_eq!(fit, "1 running · 2 queued", "at {w} px the counts take the line: the branch is cut away whole, and the numbers stay: {fit:?}");
        }
        assert_eq!(card_line("bot/nightwatch +8", Some(1), Some(2), 10.0), "bot/nightwatch +8 · 1 running · 2 queued", "a width too small to cut leaves the line alone");
        for w in [120.0, 150.0, 180.0, 220.0, 260.0, 400.0] {
            let fit = card_line("bot/日本語のとても長い名前です +8", Some(1), Some(2), w);
            assert!(fit.ends_with("+8 · 1 running · 2 queued") || fit == "1 running · 2 queued", "a name in three-byte characters is cut at a character, never inside one ({w}): {fit:?}");
        }
        assert_eq!(card_line("bot/日本語のとても長い名前です +8", Some(1), Some(2), 150.0), "1 running · 2 queued", "the name gives way whole at the default width");
        assert_eq!(card_line("bot/日本語のとても長い名前です +8", Some(1), None, 220.0), "bot/日本語のとても長い… +8 · 1 running", "the name is cut by characters, and the lead and the count stay");
    }

    #[test]
    fn a_long_branch_line_keeps_its_lead_and_is_cut_to_the_rows_width() {
        let line = "bot/nightwatch +8";
        assert_eq!(fit_branch(line, 150.0), line, "the whole line, its lead included, fits the default width");
        assert_eq!(fit_branch(line, 200.0), line);
        assert_eq!(fit_branch("bot/watcher", 120.0), "bot/watcher", "a quiet bot's branch fits the minimum width");
        assert_eq!(fit_branch(line, 120.0), "bot/night… +8", "at the minimum width the branch is what gets cut: the lead is the number the line is there for");
        assert_eq!(fit_branch(line, 135.0), "bot/nightwat… +8", "no bare space before the ellipsis, and the lead stays whole");
        assert_eq!(fit_branch(line, 10.0), line, "a width too small to cut leaves the line alone");
        assert_eq!(fit_branch("日本語のブランチ +2", 90.0), "日本語のブ… +2", "by characters, not bytes");
        assert_eq!(fit_branch("bot/a-very-long-branch-name", 120.0), "bot/a-very-l…", "a line with no lead to keep is cut like a name");
        assert_eq!(fit_branch("bot/nightwatch", 135.0), "bot/nightwatch", "a branch line short of the room is left alone");
        for w in [120.0, 128.0, 135.0, 150.0, 180.0] {
            let fit = fit_branch(line, w);
            assert!(fit.ends_with("+8"), "the lead survives every width a sidebar can be dragged to ({w}): {fit:?}");
            let fit_px = fit.chars().count() as f32 * BRANCH_EM_PX;
            assert!(fit_px <= w - BRANCH_CHROME_PX, "…and the line still fits the room it has at {w}: {fit:?} is {fit_px} px");
        }
    }

    #[test]
    fn the_width_stays_inside_both_panes_limits() {
        assert_eq!(clamp_width(50.0, 1440.0), MIN_WIDTH);
        assert_eq!(clamp_width(2000.0, 1440.0), 480.0, "the most on any window");
        assert_eq!(clamp_width(2000.0, 800.0), 320.0, "the chat keeps 480");
        assert_eq!(clamp_width(700.0, 1440.0), 480.0);
        assert_eq!(clamp_width(200.0, 500.0), MIN_WIDTH, "a tiny window still gets the minimum");
        assert_eq!(clamp_width(f32::NAN, 1440.0), 150.0);
    }

    #[test]
    fn the_width_follows_the_mouse_and_only_a_real_move_is_saved() {
        assert_eq!(dragged_width(200.0, 200.0, 240.0), 240.0, "right by 40: the sidebar grows");
        assert_eq!(dragged_width(200.0, 200.0, 150.0), 150.0);
        assert!(!should_save(200.0, 200.9));
        assert!(should_save(200.0, 201.0));
        assert!(should_save(200.0, 160.0));
    }

    #[test]
    fn the_keys_walk_the_rows_and_wrap() {
        let ids = vec!["s".to_owned(), "a".to_owned(), "b".to_owned()];
        assert_eq!(moved_selection(&ids, None, 1).as_deref(), Some("s"));
        assert_eq!(moved_selection(&ids, None, -1).as_deref(), Some("b"));
        assert_eq!(moved_selection(&ids, Some("s"), -1).as_deref(), Some("b"));
        assert_eq!(moved_selection(&ids, Some("b"), 1).as_deref(), Some("s"));
        assert_eq!(moved_selection(&ids, Some("gone"), 1).as_deref(), Some("s"), "a vanished selection starts over");
        assert_eq!(moved_selection(&[], Some("a"), 1), None);
    }
}
