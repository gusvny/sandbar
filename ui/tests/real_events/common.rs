use super::*;

pub(crate) const W: f32 = 1440.;

pub(crate) const H: f32 = 900.;

pub(crate) fn pane_shown(h: &mut Harness, pane: TaskPane) -> bool {
    h.mark_bounds(&format!("pane-{}", pane.tab_id())).is_some()
}

pub(crate) fn tab_value(h: &mut Harness, pane: TaskPane) -> Vec<String> {
    let id = format!("{}-value", pane.tab_id());
    match h.bounds_or_none(&id) {
        Some(b) => texts_in(h, b),
        None => Vec::new(),
    }
}

pub(crate) fn texts_at(h: &mut Harness, id: &str) -> Vec<String> {
    let b = h.bounds(id);
    texts_in(h, b)
}

pub(crate) fn assert_only_pane(h: &mut Harness, pane: TaskPane) {
    for other in TaskPane::ALL {
        assert_eq!(pane_shown(h, other), other == pane, "only {} is drawn ({} asked): {}", pane.pane_id(), other.pane_id(), h.text_snapshot());
    }
}

pub(crate) fn open_three_tabs(h: &mut Harness) {
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-waiting".into())));
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-running".into())));
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::File { repo: "app".into(), path: "README.txt".into() }));
    h.pump();
}

pub(crate) fn open_session(h: &mut Harness, id: &str) {
    h.dispatch(Msg::PickSession("harbor".into(), id.into()));
    assert_eq!(h.read(|s| s.state.chat("harbor").session_id.clone()), Some(id.to_owned()), "the session is open");
}

pub(crate) fn open_waiting_task(h: &mut Harness) {
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-waiting".into())));
    h.pump();
}

pub(crate) fn text_in(h: &mut Harness, area: Bounds<Pixels>, what: &str) -> Option<Bounds<Pixels>> {
    h.painted()
        .into_iter()
        .find(|p| p.text.trim() == what && p.bounds.top() >= area.top() - px(1.) && p.bounds.bottom() <= area.bottom() + px(1.))
        .map(|p| p.bounds)
}

pub(crate) fn open_running_task(h: &mut Harness) {
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-running".into())));
    h.pump();
}

pub(crate) fn texts_in(h: &mut Harness, area: Bounds<Pixels>) -> Vec<String> {
    let painted = h.painted();
    texts_in_frame(&painted, area)
}

pub(crate) fn texts_in_frame(painted: &[sandbar_ui::ui::record::PaintedText], area: Bounds<Pixels>) -> Vec<String> {
    painted
        .iter()
        .filter(|p| p.bounds.top() >= area.top() - px(1.) && p.bounds.bottom() <= area.bottom() + px(1.) && p.bounds.left() >= area.left() - px(1.) && p.bounds.right() <= area.right() + px(1.))
        .map(|p| p.text.trim().to_owned())
        .collect()
}

pub(crate) fn task_texts(h: &mut Harness) -> Vec<String> {
    h.texts_within("task-screen")
}

pub(crate) fn bot_look(h: &mut Harness, name: &str) -> sandbar_ui::botlook::Look {
    h.read(|s| s.state.bot_looks("harbor")[name])
}

pub(crate) fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.top() >= outer.top() - px(1.) && inner.bottom() <= outer.bottom() + px(1.) && inner.left() >= outer.left() - px(1.) && inner.right() <= outer.right() + px(1.)
}

pub(crate) fn mark_name(look: sandbar_ui::botlook::Look) -> String {
    format!("bot-mark-{}", look.mark.name())
}

fn names(text: &str, name: &str) -> bool {
    let cut = text.strip_suffix('…').unwrap_or(text);
    let head = cut.strip_suffix(" ·").map(str::trim).unwrap_or(cut);
    !head.is_empty() && (head == name || (name.starts_with(head) && head.chars().count() >= 3))
}

pub(crate) fn assert_wears(h: &mut Harness, area: Bounds<Pixels>, name: &str, where_: &str) {
    let look = bot_look(h, name);
    let colour = h.read(|s| s.theme.bot_colour(look.colour));
    let mark = h.painted_marks(&mark_name(look)).into_iter().find(|m| inside(m.bounds, area)).unwrap_or_else(|| panic!("{where_}: {name}'s mark ({}) is drawn in {:?}:\n{}", look.mark.name(), area, h.text_snapshot()));
    assert_eq!(mark.colour, Some(colour), "{where_}: {name}'s mark is in {name}'s colour");
    let named = h.painted().into_iter().find(|p| inside(p.bounds, area) && names(p.text.trim(), name));
    let named = named.unwrap_or_else(|| panic!("{where_}: {name} is named in {:?}:\n{}", area, h.text_snapshot()));
    assert_eq!(named.colour, Some(colour), "{where_}: {name}'s name is in {name}'s colour");
    assert!(mark.bounds.left() <= named.bounds.left() + px(1.), "{where_}: the mark comes before the name: {:?} then {:?}", mark.bounds, named.bounds);
}

pub(crate) fn colour_of(h: &mut Harness, word: &str) -> Option<Hsla> {
    h.painted().into_iter().find(|p| p.text.trim() == word && p.colour.is_some()).and_then(|p| p.colour)
}

pub(crate) fn open_orca(cx: &mut TestAppContext, name: &str, w: f32, h: f32) -> Harness {
    Harness::open_with(cx, name, w, h, |a| {
        a.project = Some("harbor".into());
        a.session = Some("s-orca".into());
    })
}

pub(crate) fn open_fin(cx: &mut TestAppContext, name: &str, w: f32, h: f32) -> Harness {
    Harness::open_with(cx, name, w, h, |a| {
        a.project = Some("harbor".into());
        a.session = Some("s-fin".into());
    })
}

pub(crate) fn copy_flash_wait() -> std::time::Duration {
    std::time::Duration::from_millis(sandbar_ui::ui::chat::FLASH_MS as u64 + 500)
}

fn click_and_wait_until(h: &mut Harness, at: gpui::Point<Pixels>, within: std::time::Duration, said: impl Fn(&[sandbar_ui::ui::record::PaintedText], usize) -> bool) -> bool {
    let frames_drawn = h.read(|s| s.frames_drawn.clone());
    let mut drawn = frames_drawn.get();
    let deadline = std::time::Instant::now() + within;
    sandbar_ui::ui::record::begin();
    h.click_at(at);
    loop {
        let painted = sandbar_ui::ui::record::end();
        let now = frames_drawn.get();
        let frames = (now - drawn) as usize;
        drawn = now;
        if said(&painted, frames) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        sandbar_ui::ui::record::begin();
        h.pump();
    }
}

pub(crate) fn click_and_wait_for_text(h: &mut Harness, at: gpui::Point<Pixels>, needle: &str, within: std::time::Duration) -> bool {
    click_and_wait_until(h, at, within, |painted, _| painted.iter().any(|p| p.text.contains(needle)))
}

pub(crate) fn click_and_wait_for_word(h: &mut Harness, at: gpui::Point<Pixels>, word: &str, was: &str, within: std::time::Duration) -> bool {
    click_and_wait_until(h, at, within, |painted, frames| {
        let words: Vec<bool> = painted.iter().filter_map(|p| match (p.text.contains(word), p.text.contains(was)) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            _ => None,
        }).collect();
        words.len() == frames && words.iter().any(|w| *w)
    })
}

pub(crate) fn assert_no_text_under(h: &mut Harness, box_: Bounds<Pixels>, where_: &str) {
    let pane = h.bounds("chat-pane");
    for p in h.painted().iter().filter(|p| p.bounds.top() >= pane.top() - px(1.) && p.bounds.bottom() <= pane.bottom() + px(1.)) {
        let inside = p.bounds.left() >= box_.left() && p.bounds.right() <= box_.right() && p.bounds.top() >= box_.top() && p.bounds.bottom() <= box_.bottom();
        assert!(inside || !p.bounds.intersects(&box_), "{where_}: no text is under the box {box_:?}: {:?} {:?}", p.text, p.bounds);
    }
}

pub(crate) fn page_message(id: i64, marker: &str) -> serde_json::Value {
    json!({"id": id, "at": "2026-01-02T08:01:00Z", "role": "assistant", "status": "done",
           "text": format!("```html\n<!-- {marker} -->\n<h1>{marker}</h1>\n<p>A page the agent wrote.</p>\n```")})
}

pub(crate) fn user_message(id: i64, text: &str) -> serde_json::Value {
    json!({"id": id, "at": "2026-01-02T08:01:00Z", "role": "user", "text": text})
}

pub(crate) fn open_manta(h: &mut Harness, messages: Vec<serde_json::Value>) {
    h.fake.set_messages("s-manta", messages);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
}

pub(crate) fn assistant_message(id: i64, text: &str) -> serde_json::Value {
    json!({"id": id, "at": "2026-01-02T08:01:00Z", "role": "assistant", "status": "done", "text": text})
}

pub(crate) fn a_long_reply(n: u32) -> String {
    format!(
        "## Answer {n}\n\nThe transcript behind the composer is rebuilt on every frame, and its Markdown was \
parsed again each time: prose, lists, and code all allocate, so the cost of a frame grew with the whole \
conversation and typing — one keystroke, one frame — paid for it.\n\n- the parse is kept per text\n- a frame re-parses only what changed\n- the streaming message is what changes\n\n```rust\nfn main() {{ println!(\"answer {n}\"); }}\n```\n\nOne more paragraph, so the reply wraps past a line or two at the column's measure, with a \
[link](https://example.org) and some `inline code` in it."
    )
}

pub(crate) fn cache_misses(h: &mut Harness) -> u64 {
    h.read(|s| s.state.chat("harbor").markdown.borrow().parses())
}

pub(crate) fn parses(h: &mut Harness) -> u64 {
    cache_misses(h)
}

pub(crate) fn frames(h: &mut Harness) -> (u64, u64) {
    h.read(|s| (s.frames_drawn.get(), s.composer_frames.get()))
}

pub(crate) fn a_long_transcript(h: &mut Harness, rows: usize) {
    let mut messages = Vec::with_capacity(rows);
    for i in 0..rows {
        if i % 2 == 0 {
            messages.push(user_message(i as i64 + 1, &format!("Question {i}")));
        } else {
            messages.push(assistant_message(i as i64 + 1, &a_long_reply(i as u32)));
        }
    }
    h.fake.set_messages("s-manta", messages);
    h.dispatch(Msg::PickSession("harbor".into(), "s-manta".into()));
}

pub(crate) fn rows_built(h: &mut Harness) -> u64 {
    h.read(|s| s.rows_built.get())
}

pub(crate) fn readers_row(h: &mut Harness) -> (usize, f32) {
    let row = h.read(|s| sandbar_ui::viewport::Anchor::capture(&s.chat_laid, -f32::from(s.chat_scroll.offset().y), false).map(|a| a.row)).expect("the transcript has rows");
    let list = h.bounds("chat-list");
    let top = h.bounds(&format!("chat-row-{row}")).top() - list.top();
    (row, f32::from(top))
}

pub(crate) fn task_row(id: &str, title: &str, state: &str, owner: Option<&str>) -> serde_json::Value {
    let now = chrono::Local::now().to_rfc3339();
    json!({
        "id": id, "project": "harbor", "title": title, "desc": "", "state": state,
        "workflow": "quickdev", "created_by": owner.unwrap_or("host"), "owner": owner,
        "created_at": now, "modified_at": now,
        "worktrees": [{"repo": "app", "branch": owner.map(|o| format!("bot/{o}")).unwrap_or_else(|| format!("task/{id}")), "base_commit": "b0", "commit": null}]
    })
}

pub(crate) fn landed_row(id: &str, name: &str) -> serde_json::Value {
    let now = chrono::Local::now().to_rfc3339();
    json!({
        "id": id, "project": "harbor", "title": format!("task {id}"), "desc": "",
        "state": "closed", "close_state": "completed", "workflow": "quickdev",
        "created_by": name, "owner": name, "created_at": now, "modified_at": now,
        "worktrees": [{"repo": "app", "branch": format!("bot/{name}"), "base_commit": "b0", "commit": format!("c-{id}")}]
    })
}

pub(crate) fn push_task(h: &mut Harness, task: serde_json::Value) {
    h.fake.push_task(task);
    h.tick();
}

pub(crate) fn open_task_tab(h: &mut Harness, id: &str) {
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task(id.to_owned())));
    h.pump();
}
