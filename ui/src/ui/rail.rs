//! The right rail: Tasks (three fixed groups: the ones that wait for the person pinned on
//! top, running next, done folded at the bottom) and Files (a tree per repository, lazily
//! listed), and the centre tab that shows a file's content, read-only. The sessions live in
//! the left sidebar; the rail no longer lists them.

use gpui::*;

use crate::ui::record;
use crate::bot;
use crate::botlook::{self, Look};
use crate::copy::Source;
use crate::filetree::{self, TreeRow};
use crate::model::{Outcome, Task};
use crate::previews;
use crate::state::*;
use crate::strings;
use crate::statusbar;
use crate::tasklist::{self, Group};
use crate::taskactions::TaskAction;
use crate::ui::app::{RailDown, RailLeft, RailOpen, RailRight, RailUp, Shell};
use crate::ui::kit;
use crate::ui::knowledge;
use crate::ui::parts::*;
use crate::ui::theme::{Theme, fade};

const TITLE_MIN_PX: f32 = 96.;
const REASON_SHARE_MIN_PX: f32 = 240.;

pub fn render(app: &mut Shell, project: &str, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    // The selected row (set by the list just drawn) is scrolled into view: on the keys, and
    // for a file asked at start also to the end of its name when the row is wider than the rail.
    if app.rail_scroll_pending > 0 {
        if let Some(i) = app.rail_selected_index {
            app.rail_scroll_pending -= 1;
            app.rail_scroll.scroll_to_item(i);
        }
    }
    let _ = window;
    let rail = app.state.rail;
    // The tasks segment pins the group that waits for the person above the scrolling list;
    // the other segments have no pinned part.
    let (pinned, body) = match rail {
        RailTab::Tasks => tasks(app, project, &t, cx),
        RailTab::Files => (None, files(app, project, &t, cx)),
        RailTab::Knowledge => (None, knowledge(app, project, &t, cx)),
    };
    let focus = app.rail_focus.clone();
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h_0()
        .track_focus(&focus)
        .key_context("Rail")
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, _| {
            // A field inside the rail (the knowledge search box) focuses itself on the press
            // and says so; the rail must not take the focus back from it.
            if !window.default_prevented() {
                window.focus(&this.rail_focus);
            }
        }))
        .on_action(cx.listener(|this, _: &RailUp, _, cx| this.rail_key(RailKey::Up, cx)))
        .on_action(cx.listener(|this, _: &RailDown, _, cx| this.rail_key(RailKey::Down, cx)))
        .on_action(cx.listener(|this, _: &RailOpen, window, cx| {
            this.rail_key(RailKey::Open, cx);
            // Enter on a knowledge row opens the reader: that is what the person looks at
            // now, so its keys scroll it. Any other row leaves the rail's keys where they are.
            if matches!(this.state.active_of(&this.selected_id()), CentreTab::Knowledge { .. }) {
                window.focus(&this.reader_focus);
            }
        }))
        .on_action(cx.listener(|this, _: &RailRight, _, cx| this.rail_key(RailKey::Right, cx)))
        .on_action(cx.listener(|this, _: &RailLeft, _, cx| this.rail_key(RailKey::Left, cx)))
        .child(
            div().flex_shrink_0().flex().flex_col().p(px(10.)).pb_0().child(
                div().flex().rounded_lg().bg(t.panel).p(px(2.)).child(
                    seg("rail.tasks", rail == RailTab::Tasks, &t, cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::ShowRail(RailTab::Tasks), cx))),
                )
                .child(seg("rail.files", rail == RailTab::Files, &t, cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::ShowRail(RailTab::Files), cx))))
                .child(seg("rail.knowledge", rail == RailTab::Knowledge, &t, cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::ShowRail(RailTab::Knowledge), cx)))),
            ),
        )
        .child(
            div().flex().flex_col().flex_1().min_h_0()
                .children(pinned)
                .child(div().id("rail-body").debug_selector(|| "rail-body".to_owned()).flex().flex_col().flex_1().min_h_0().overflow_scroll().track_scroll(&app.rail_scroll).p(px(10.)).children(body)),
        )
        .child(status_bar(app, &project, &t, cx))
        .into_any_element()
}

/// The status bar: always at the foot of the rail. Left, what sandbar is doing in plain
/// words; right, the version chip. While the control plane is not all green the same bar is
/// the health notice instead (the sentence, Try again, a collapsed Details).
fn status_bar(app: &mut Shell, project: &str, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let health = app.state.health.health.clone();
    let notice = match &health {
        Health::Unknown | Health::Ok => None,
        Health::Unreachable(_) | Health::Degraded(_) => Some(()),
    };
    let bar = div().flex_shrink_0().w_full().border_t_1().border_color(t.line).px(px(10.)).py(px(5.)).text_size(px(12.)).flex().flex_col().gap_1();
    let bar = match notice {
        // The health notice, in the bar's place: one place for it, not two.
        Some(()) => {
            let line = health_line(&health, t).unwrap_or_default();
            let show = app.state.health.show_details;
            let details_label: SharedString = if show { strings::t("health.hide_details").into() } else { strings::t("health.details").into() };
            let raw = app.state.health.raw.clone();
            let checking = app.state.health.checking;
            bar.bg(t.notice_bg)
                .child(
                    div().flex().items_center().gap_2()
                        .child(div().flex_shrink_0().size(px(7.)).rounded_full().bg(t.bad))
                        .child(label(line, px_size(12.), t.text).min_w_0().whitespace_nowrap().overflow_hidden())
                        .child(div().id("health-retry").flex_shrink_0().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::HealthRetry, cx))).child(button(strings::t("health.try_again"), t).text_size(px(12.))).opacity(if checking { 0.5 } else { 1.0 }))
                        .child(div().flex_shrink_0().id("health-details").cursor_pointer().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleHealthDetails, cx))).child(muted(details_label, t)).child(label("▾", px_size(10.), t.muted))),
                )
                .children(show.then(|| {
                    div().flex().flex_col().gap_1().child(muted(strings::t("health.fix"), t)).child(mono(raw).text_color(t.muted).whitespace_normal())
                }))
        }
        None => {
            let activity = statusbar::activity_sentence(app.state.activity(project));
            let version = statusbar::version_chip(&app.state.version_build, &app.state.version);
            let busy = activity != strings::t("status.idle");
            bar.child(
                div().flex().items_center().gap_2()
                    .children(busy.then(|| run_dot(t.warn)))
                    .child(label(activity, px_size(12.), t.muted).min_w_0().whitespace_nowrap().overflow_hidden())
                    .child(div().flex_1())
                    .child(label(version, px_size(11.5), t.muted).font_family("Menlo").flex_shrink_0())
                    // The only way into Settings: a quiet gear; its name is the tooltip.
                    .child(
                        div()
                            .id("open-settings")
                            .debug_selector(|| "open-settings".to_owned())
                            .px(px(5.))
                            .py(px(3.))
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(t.muted)
                            .hover(|s| s.bg(t.panel).text_color(t.text))
                            .tooltip(|_, cx| tip(strings::t("settings.title"), cx))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::OpenSheet(Sheet::Settings { section: SettingsSection::Appearance }), cx)))
                            .child(svg().path("icons/gear.svg").size(px(14.)).text_color(t.muted)),
                    ),
            )
        }
    };
    bar.into_any_element()
}

impl Shell {
    /// A key in the rail: reduce it; the row now selected is scrolled into view.
    pub fn rail_key(&mut self, key: RailKey, cx: &mut Context<Self>) {
        self.dispatch(Msg::RailKey(key), cx);
        self.rail_scroll_pending = self.rail_scroll_pending.max(1);
    }
}

/// One segment of a segmented control.
fn seg(id: &'static str, on: bool, t: &Theme, on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static) -> Stateful<Div> {
    let title: SharedString = strings::t(id).to_owned().into();
    div().id(ElementId::Name(format!("seg-{id}").into())).flex_1().flex().justify_center().items_center().py_1().rounded_md().text_size(px(12.5)).text_color(if on { t.text } else { t.muted }).bg(if on { t.bg } else { gpui::transparent_black() }).shadow(if on { vec![sm()] } else { vec![] }).cursor_pointer().on_click(on_click).child(label(title, px_size(12.5), if on { t.text } else { t.muted }))
}

fn sm() -> BoxShadow {
    BoxShadow { color: gpui::black().opacity(0.1), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.) }
}

/// The tasks segment: the group that waits for the person, pinned above the scrolling list,
/// then the fixed order below it (in progress, done). There is no filter. Every row is one
/// line at 26 px; exactly two kinds of row say more: one that waits for the person (its
/// reason and the one action the task view offers), and the one the person is looking at
/// (its id, the step or state, and this turn's time).
fn tasks(app: &mut Shell, project: &str, t: &Theme, cx: &mut Context<Shell>) -> (Option<AnyElement>, Vec<AnyElement>) {
    let groups = app.state.rail_groups(project);
    let collapsed = app.state.rail_collapsed.clone();
    let selected = app.state.rail_selected.clone();
    let now = now_ms();
    let has_any = app.state.tasks.get(project).is_some_and(|ts| !ts.is_empty());
    // The reason a waiting row says: the detail's when its tab holds one, else the row's own
    // field. The list on an older server sends neither, and the row falls back to its state.
    let reasons: std::collections::BTreeMap<String, String> = app.state.tasks.get(project).into_iter().flatten().filter_map(|task| waiting_reason(app, task).map(|r| (task.id.clone(), r))).collect();
    let branch = app.state.project(project).and_then(|p| p.branch.clone());
    let titles: std::collections::BTreeMap<String, bot::RailTitle> = app.state.tasks.get(project).into_iter().flatten().map(|t| (t.id.clone(), bot::rail_title_parts(t, branch.as_deref()))).collect();
    let looks = app.state.bot_looks(project);
    let owners = Owners { titles: &titles, looks: &looks };
    app.rail_selected_index = None;
    // Pinned: the waiting group never scrolls. Its rows are always on screen, so they take
    // no place in the scroll container's children (the keys' scroll index).
    let pinned = groups.iter().find(|(g, _)| *g == Group::Waiting).map(|(_, list)| pinned_group(list, selected.as_deref(), t, cx, project, &reasons, &owners));
    // The scroll container's children in order; the selected row's place is kept for the keys.
    let mut index = 0usize;
    let mut selected_index = None;
    let mut col: Vec<AnyElement> = Vec::new();
    if !has_any {
        col.push(label(strings::t("rail.no_tasks"), px_size(13.), t.muted).into_any_element());
    }
    for (group, list) in groups.iter().filter(|(g, _)| *g != Group::Waiting) {
        let folded = collapsed.is_collapsed(*group);
        let oldest = (*group == Group::InProgress).then(|| tasklist::oldest_elapsed(list, now)).flatten();
        col.push(group_header(*group, list.len(), folded, oldest, t, cx).into_any_element());
        index += 1;
        if folded {
            continue;
        }
        if *group == Group::Done {
            // Done is cut by local day; `Earlier` draws its first page of folded rows and one
            // Show more row. A day with nothing is not drawn.
            for (day, day_tasks) in tasklist::done_by_day(list, now) {
                col.push(day_header(day, day_tasks.len(), t).into_any_element());
                index += 1;
                let rows = tasklist::fold_done(&day_tasks);
                let all = app.state.rail_done_all;
                let shown = if day == tasklist::Day::Earlier && !all { rows.len().min(tasklist::EARLIER_LIMIT) } else { rows.len() };
                for row in &rows[..shown] {
                    let on = selected.as_deref() == Some(row.task.id.as_str());
                    if on {
                        selected_index = Some(index);
                    }
                    index += 1;
                    col.push(done_row(row, on, now, t, cx, project, &owners).into_any_element());
                }
                if day == tasklist::Day::Earlier && !all && rows.len() > tasklist::EARLIER_LIMIT {
                    col.push(show_more_row(t, cx).into_any_element());
                    index += 1;
                }
            }
        } else if *group == Group::Queued {
            for task in list {
                let on = selected.as_deref() == Some(task.id.as_str());
                if on {
                    selected_index = Some(index);
                }
                index += 1;
                col.push(queued_row(task, on, t, cx, project, &owners).into_any_element());
            }
        } else {
            for task in list {
                let on = selected.as_deref() == Some(task.id.as_str());
                if on {
                    selected_index = Some(index);
                }
                index += 1;
                col.push(running_row(task, on, now, t, cx, project, &owners).into_any_element());
            }
        }
    }
    app.rail_selected_index = selected_index;
    col.push(div().mt_2().px_1().child(label(strings::t("rail.tasks_keys"), px_size(11.), fade(t.muted, 0.8))).into_any_element());
    (pinned, col)
}

/// The reason a waiting task carries: the detail's when the task has one, else the row's
/// own field, said without the control plane's machine class. The whole reason is kept:
/// the wait kind reads its `Open questions:` part, while the row's reason line shows only
/// its first line. `None` means the row falls back to the state's words rather than
/// inventing a reason.
fn waiting_reason(app: &Shell, task: &Task) -> Option<String> {
    app.state.task_tabs.get(&task.id).and_then(|tt| tt.reason()).or_else(|| task.reason.as_deref().map(crate::model::reason_words)).filter(|r| !r.trim().is_empty())
}

/// The waiting group, pinned at the top of the rail on its own background: the heading with
/// the count of tasks that wait for the person, then one reason row each.
fn pinned_group(list: &[Task], selected: Option<&str>, t: &Theme, cx: &mut Context<Shell>, project: &str, reasons: &std::collections::BTreeMap<String, String>, owners: &Owners) -> AnyElement {
    let count = list.len();
    div()
        .flex_shrink_0()
        .px(px(10.))
        .pt(px(10.))
        .child(
            div()
                .id("rail-pinned")
                .debug_selector(|| "rail-pinned".to_owned())
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .rounded_lg()
                .border_1()
                .border_color(t.tint(t.violet, 0.22))
                .bg(t.tint(t.violet, 0.10))
                .p(px(6.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_1()
                        .py(px(2.))
                        .child(label(strings::t(Group::Waiting.heading()), px_size(11.5), t.violet).font_weight(FontWeight::SEMIBOLD))
                        .child(label(count.to_string(), px_size(11.), t.violet)),
                )
                .children(list.iter().map(|task| waiting_row(task, selected == Some(task.id.as_str()), reasons.get(&task.id).map(String::as_str), t, cx, project, owners))),
        )
        .into_any_element()
}

/// The id of a group's heading, as the tests find it (`group-done`).
fn group_selector(group: Group) -> &'static str {
    match group {
        Group::Waiting => "group-waiting",
        Group::Queued => "group-queued",
        Group::InProgress => "group-in_progress",
        Group::Done => "group-done",
    }
}

/// A group's heading: chevron for the folded group, the word, the count, and — for In
/// progress — the oldest age at the right, so a stall is visible without every row saying a
/// number.
fn group_header(group: Group, count: usize, folded: bool, oldest: Option<String>, t: &Theme, cx: &mut Context<Shell>) -> Stateful<Div> {
    let mut head = div().id(ElementId::Name(format!("group-{}", group.key()).into())).debug_selector(move || group_selector(group).to_owned()).w_full().flex().items_center().gap_1().mt_1().px_1().py(px(2.)).rounded_md();
    if group.is_closed() {
        let chevron: &'static str = if folded { "▸" } else { "▾" };
        head = head.child(label(chevron, px_size(9.), t.muted));
    }
    head = head
        .child(label(strings::t(group.heading()), px_size(11.5), t.muted).font_weight(FontWeight::SEMIBOLD))
        .child(label(count.to_string(), px_size(11.), fade(t.muted, 0.8)));
    if let Some(oldest) = oldest {
        let said = strings::tf("rail.oldest", &[("t", &oldest)]);
        head = head.child(div().ml_auto()).child(label(said, px_size(12.), t.muted).font_family("Menlo"));
    }
    if group.is_closed() {
        head = head.cursor_pointer().hover(|s| s.bg(t.panel)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleGroup(group), cx)));
    }
    head
}

/// A day's heading inside Done: the word and the count, only for a day that has rows.
fn day_header(day: tasklist::Day, count: usize, t: &Theme) -> Stateful<Div> {
    div()
        .id(ElementId::Name(format!("day-{}", day.key()).into()))
        .debug_selector(move || format!("day-{}", day.key()))
        .w_full()
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .py(px(2.))
        .child(label(strings::t(day.heading()), px_size(12.), t.muted).font_weight(FontWeight::SEMIBOLD))
        .child(label(count.to_string(), px_size(12.), fade(t.muted, 0.8)))
}

/// The row that adds the rest of `Earlier`: one muted line, a click and the list grows.
fn show_more_row(t: &Theme, cx: &mut Context<Shell>) -> Stateful<Div> {
    div()
        .id("done-show-more")
        .debug_selector(|| "done-show-more".to_owned())
        .w_full()
        .flex()
        .items_center()
        .h(px(26.))
        .pl(px(28.))
        .pr(px(10.))
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(t.panel))
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::ShowMoreDone, cx)))
        .child(label(strings::t("rail.show_more"), px_size(12.), t.muted).line_height(px(16.)))
}

/// A row's root: the id, the selected tint and 2 px accent inset, the hover, and the click
/// that selects it and opens its task. `tall` is the row's second line: a waiting row's
/// reason or the selected row's detail.
fn row_root(task: &Task, selected: bool, tall: bool, t: &Theme, cx: &mut Context<Shell>, project: &str, tooltip: SharedString) -> Stateful<Div> {
    let p = project.to_owned();
    let id = task.id.clone();
    let id2 = task.id.clone();
    let idsel = task.id.clone();
    let tall = tall || !task.warnings.is_empty();
    let mut root = div()
        .id(ElementId::Name(format!("task-{}", task.id).into()))
        .debug_selector(move || format!("task-{idsel}"))
        .w_full()
        .flex()
        .flex_col()
        .min_h(px(if tall { 46. } else { 26. }))
        .rounded_md()
        .border_l_2()
        .border_color(if selected { t.accent } else { gpui::transparent_black() })
        .cursor_pointer()
        .hover(|s| s.bg(t.panel))
        .bg(if selected { t.tint(t.accent, 0.12) } else { gpui::transparent_black() })
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.dispatch(Msg::RailSelect(Some(id2.clone())), cx);
            this.dispatch(Msg::OpenTab(p.clone(), CentreTab::Task(id.clone())), cx)
        }))
        .tooltip(move |_, cx| tip(tooltip.clone(), cx));
    root = if tall { root.py(px(2.)) } else { root.h(px(26.)) };
    root
}

fn warnings_lines(task: &Task, t: &Theme) -> Option<Div> {
    let id = task.id.clone();
    (!task.warnings.is_empty()).then(|| {
        div()
            .debug_selector(move || format!("task-warning-{id}"))
            .flex()
            .flex_col()
            .gap_y(px(2.))
            .pl(px(28.))
            .pr(px(10.))
            .children(task.warnings.iter().map(|w| label(w.clone(), px_size(12.), t.warn).line_height(px(16.)).min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis()))
    })
}

/// The title line: the mark, the title (a bot's name first), and the right slot.
fn title_line(task: &Task, title: Option<&bot::RailTitle>, right: AnyElement, look: Option<Look>, t: &Theme) -> Div {
    div().flex().items_center().gap(px(6.)).h(px(26.)).px(px(10.)).child(mark_slot(task, look, t)).child(title_slot(task, title, look, t)).child(id_slot(task, t)).child(right)
}

fn id_slot(task: &Task, t: &Theme) -> Div {
    div().flex_shrink_0().child(label(task.id.clone(), px_size(12.), t.muted).font_family("Menlo").line_height(px(16.)).whitespace_nowrap())
}

struct Owners<'a> {
    titles: &'a std::collections::BTreeMap<String, bot::RailTitle>,
    looks: &'a std::collections::BTreeMap<String, Look>,
}

impl<'a> Owners<'a> {
    fn look(&self, task: &Task) -> Option<Look> {
        let name = tasklist::bot_owner(task)?;
        Some(self.looks.get(name).copied().unwrap_or_else(|| botlook::of_name(name)))
    }
}

fn mark_slot(task: &Task, look: Option<Look>, t: &Theme) -> Div {
    let slot = div().w(px(12.)).h(px(16.)).flex_shrink_0().flex().items_center().justify_center();
    if let Some(look) = look {
        return slot.child(kit::bot_mark(look.mark, t.bot_colour(look.colour), kit::BOT_MARK));
    }
    if task.outcome() == Outcome::Working && task.is_open() {
        slot.child(label("●", px(11.), t.accent).line_height(px(16.)))
    } else {
        slot.child(label("·", px(12.), t.muted).line_height(px(16.)))
    }
}

fn title_slot(task: &Task, title: Option<&bot::RailTitle>, look: Option<Look>, t: &Theme) -> Div {
    let slot = div().flex().items_center().flex_1().min_w(px(TITLE_MIN_PX)).overflow_hidden();
    let parts = title.cloned().unwrap_or_else(|| bot::RailTitle { owner: tasklist::bot_owner(task).map(str::to_owned), text: task.title.clone() });
    let title: SharedString = parts.text.into();
    let title = label(title, px_size(13.), t.text).line_height(px(18.)).flex_1().min_w(px(TITLE_MIN_PX)).whitespace_nowrap().overflow_hidden().text_ellipsis();
    match parts.owner {
        Some(name) => slot.child(label(strings::tf("bot.rail_prefix", &[("name", &name)]), px_size(13.), look.map(|l| t.bot_colour(l.colour)).unwrap_or(t.violet)).line_height(px(18.)).flex_shrink().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis()).child(title),
        None => slot.child(title),
    }
}

/// The right slot of a row that is running or done: how old it is, in the mono face.
fn age_right(task: &Task, now: i64, t: &Theme) -> AnyElement {
    match tasklist::elapsed(task, now) {
        Some(age) => label(age, px_size(12.), t.muted).font_family("Menlo").line_height(px(16.)).flex_shrink_0().into_any_element(),
        None => div().into_any_element(),
    }
}

/// The right slot of a row that waits: one coloured word.
fn wait_right(task: &Task, reason: Option<&str>, t: &Theme) -> Div {
    let kind = tasklist::wait_kind(task, reason);
    label(strings::t(kind.word()), px_size(12.), tone(tasklist::wait_tone(task, reason), t)).font_family("Menlo").line_height(px(16.)).flex_shrink_0()
}

fn tone(tone: tasklist::WaitTone, t: &Theme) -> Hsla {
    match tone {
        tasklist::WaitTone::Warn => t.warn,
        tasklist::WaitTone::Violet => t.violet,
        tasklist::WaitTone::Bad => t.bad,
    }
}

/// The second line of a waiting row: the first line of its reason in the state's colour,
/// and at the right end its one action, a quiet link that dispatches exactly what the task
/// view's button does. The full reason still decides the row's word and colour.
fn reason_line(task: &Task, reason: Option<&str>, t: &Theme, cx: &mut Context<Shell>) -> Div {
    let said = reason.and_then(|r| r.lines().next()).map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned).unwrap_or_else(|| strings::t("rail.waiting").to_owned());
    let mut line = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(6.))
        .gap_y(px(2.))
        .min_h(px(16.))
        .pl(px(28.))
        .pr(px(10.))
        .child(label(said, px_size(12.), tone(tasklist::wait_tone(task, reason), t)).line_height(px(16.)).flex_1().min_w(px(REASON_SHARE_MIN_PX)).whitespace_nowrap().overflow_hidden().text_ellipsis());
    let action = match tasklist::wait_action(task) {
        Some(TaskAction::Continue) => Some((strings::t("task.continue"), Msg::Continue(task.id.clone()))),
        Some(TaskAction::Approve) => Some((strings::t("task.approve"), Msg::Approve(task.id.clone()))),
        // A danger action stays in the task view; a waiting row offers only the one the
        // task view's primary button offers.
        _ => None,
    };
    if let Some((word, msg)) = action {
        let id = task.id.clone();
        line = line.child(
            div()
                .id(ElementId::Name(format!("task-action-{}", task.id).into()))
                .debug_selector(move || format!("task-action-{id}"))
                .flex_shrink_0()
                .ml_auto()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.dispatch(msg.clone(), cx);
                }))
                .child(label(word, px_size(12.), t.accent).line_height(px(16.)).font_weight(FontWeight::SEMIBOLD)),
        );
    }
    line
}

/// The second line of the selected row: its id, the step or state, and this turn's time.
fn detail_line_view(task: &Task, now: i64, t: &Theme) -> Stateful<Div> {
    let id = task.id.clone();
    let said = tasklist::detail_line(task, now);
    div()
        .id(ElementId::Name(format!("task-detail-{}", task.id).into()))
        .debug_selector(move || format!("task-detail-{id}"))
        .flex()
        .items_center()
        .h(px(16.))
        .pl(px(28.))
        .pr(px(10.))
        .child(label(said, px_size(12.), t.muted).font_family("Menlo").line_height(px(16.)).min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis())
}

/// A running task's row: one line at 26 px. Selected, it says one more line.
fn running_row(task: &Task, selected: bool, now: i64, t: &Theme, cx: &mut Context<Shell>, project: &str, owners: &Owners) -> Stateful<Div> {
    let mut row = row_root(task, selected, selected, t, cx, project, task.title.clone().into()).child(title_line(task, owners.titles.get(&task.id), age_right(task, now, t), owners.look(task), t));
    if selected {
        row = row.child(detail_line_view(task, now, t));
    }
    row.children(warnings_lines(task, t)).children(pr_chips_line(task, t, cx))
}

/// A done row: one line at 26 px, its age at the right; folded retries say `×N` instead and
/// carry every id in their tooltip. Selected, it says its detail line.
fn done_row(row: &tasklist::DoneRow, selected: bool, now: i64, t: &Theme, cx: &mut Context<Shell>, project: &str, owners: &Owners) -> Stateful<Div> {
    let right = if row.count > 1 {
        label(strings::tf("rail.folded", &[("n", &row.count.to_string())]), px_size(12.), t.muted).font_family("Menlo").line_height(px(16.)).flex_shrink_0().into_any_element()
    } else {
        age_right(&row.task, now, t)
    };
    let tooltip: SharedString = if row.count > 1 { row.ids.join(" · ").into() } else { row.task.title.clone().into() };
    let mut line = row_root(&row.task, selected, selected, t, cx, project, tooltip).child(title_line(&row.task, owners.titles.get(&row.task.id), right, owners.look(&row.task), t));
    if selected {
        line = line.child(detail_line_view(&row.task, now, t));
    }
    line.children(warnings_lines(&row.task, t)).children(pr_chips_line(&row.task, t, cx))
}

fn queued_row(task: &Task, selected: bool, t: &Theme, cx: &mut Context<Shell>, project: &str, owners: &Owners) -> Stateful<Div> {
    let right = match tasklist::queue_place(task) {
        Some(place) => label(place, px_size(12.), t.warn).font_family("Menlo").line_height(px(16.)).flex_shrink_0().into_any_element(),
        None => div().into_any_element(),
    };
    let said = [tasklist::queue_holding(task), tasklist::queue_since(task)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let line = if said.is_empty() { strings::t("rail.queued").to_owned() } else { said };
    row_root(task, selected, true, t, cx, project, task.title.clone().into())
        .child(title_line(task, owners.titles.get(&task.id), right, owners.look(task), t))
        .child(
            div()
                .flex()
                .items_center()
                .h(px(16.))
                .pl(px(28.))
                .pr(px(10.))
                .child(label(line, px_size(12.), t.muted).line_height(px(16.)).min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis()),
        )
        .children(warnings_lines(task, t))
}

/// A waiting task's row: the title line and its reason line, 46 px in all.
fn waiting_row(task: &Task, selected: bool, reason: Option<&str>, t: &Theme, cx: &mut Context<Shell>, project: &str, owners: &Owners) -> Stateful<Div> {
    row_root(task, selected, true, t, cx, project, task.title.clone().into()).child(title_line(task, owners.titles.get(&task.id), wait_right(task, reason, t).into_any_element(), owners.look(task), t)).child(reason_line(task, reason, t, cx)).children(warnings_lines(task, t)).children(pr_chips_line(task, t, cx))
}


fn pr_chip_dot(pr: &crate::model::PrItem, t: &Theme) -> Hsla {
    let ci = pr.ci_state.to_uppercase();
    let ms = pr.merge_state.to_uppercase();
    if pr.state.eq_ignore_ascii_case("MERGED") {
        return t.ok;
    }
    if ci == "FAILURE" || ci == "ERROR" || ci == "TIMED_OUT" || ms == "CONFLICTING" {
        return t.bad;
    }
    if ci == "PENDING" || ci == "IN_PROGRESS" || ci == "QUEUED" {
        return t.warn;
    }
    if ci == "SUCCESS" {
        return t.ok;
    }
    t.muted
}

fn pr_chip_tip(pr: &crate::model::PrItem) -> String {
    let mut s = strings::tf("task.pr_tip", &[
        ("repo", &pr.repo),
        ("n", &pr.number.to_string()),
        ("ci", if pr.ci_state.is_empty() { "-" } else { &pr.ci_state }),
        ("review", if pr.review_state.is_empty() { "-" } else { &pr.review_state }),
        ("ms", if pr.merge_state.is_empty() { "-" } else { &pr.merge_state }),
    ]);
    if pr.state.eq_ignore_ascii_case("MERGED") {
        s.push_str(" · ");
        s.push_str(strings::t("task.pr_merged"));
    }
    s
}

fn pr_chips_line(task: &Task, t: &Theme, cx: &mut Context<Shell>) -> Option<Div> {
    if task.prs.is_empty() {
        return None;
    }
    let mut line = div().flex().flex_wrap().items_center().gap(px(4.)).pl(px(10.)).pr(px(6.)).pb(px(4.));
    for (idx, pr) in task.prs.iter().take(3).enumerate() {
        let short = pr.repo.rsplit('/').next().unwrap_or(&pr.repo).to_owned();
        let text = strings::tf("task.pr_chip_label", &[("repo", &short), ("n", &pr.number.to_string())]);
        let url = pr.url.clone();
        let sel_chip = format!("task-pr-chip-{}", pr.repo);
        let sel_copy = format!("task-pr-copy-{}", pr.repo);
        let id_chip = format!("task-pr-chip-el-{}-{idx}", task.id);
        let id_copy = format!("task-pr-copy-el-{}-{idx}", task.id);
        let tip_text: SharedString = pr_chip_tip(pr).into();
        let dot = pr_chip_dot(pr, t);
        line = line.child(
            div()
                .id(ElementId::Name(id_chip.into()))
                .debug_selector(move || sel_chip.clone())
                .flex()
                .items_center()
                .gap(px(4.))
                .px(px(5.))
                .py(px(1.))
                .rounded_md()
                .border_1()
                .border_color(t.line)
                .bg(t.panel)
                .cursor_pointer()
                .tooltip(move |_, cx| tip(tip_text.clone(), cx))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.dispatch(Msg::OpenExternal(url.clone()), cx);
                }))
                .child(div().flex_shrink_0().size(px(6.)).rounded_full().bg(dot))
                .child(label(text, px(11.), t.text).line_height(px(14.)))
                .child(
                    div()
                        .id(ElementId::Name(id_copy.into()))
                        .debug_selector(move || sel_copy.clone())
                        .px(px(3.))
                        .cursor_pointer()
                        .on_click(cx.listener({
                            let copy_url = pr.url.clone();
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
                            }
                        }))
                        .child(label(strings::t("task.pr_copy"), px(10.), t.muted).line_height(px(14.))),
                ),
        );
    }
    if task.prs.len() > 3 {
        let more_text = strings::tf("task.pr_more", &[("n", &(task.prs.len() - 3).to_string())]);
        let id = task.id.clone();
        let project = task.project.clone();
        line = line.child(
            div()
                .id(ElementId::Name(format!("task-pr-more-el-{}", task.id).into()))
                .debug_selector(|| "task-pr-more".to_owned())
                .flex_shrink_0()
                .px(px(5.))
                .py(px(1.))
                .rounded_md()
                .border_1()
                .border_color(t.line)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.dispatch(Msg::RailSelect(Some(id.clone())), cx);
                    this.dispatch(Msg::OpenTab(project.clone(), CentreTab::Task(id.clone())), cx);
                }))
                .child(label(more_text, px(11.), t.muted).line_height(px(14.))),
        );
    }
    Some(line)
}

// ---- knowledge --------------------------------------------------------------


/// The Knowledge segment: the search box, then the groups and their rows (every row a
/// direct child of the scroll container, as the other segments).
fn knowledge(app: &mut Shell, project: &str, t: &Theme, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let mut col: Vec<AnyElement> = vec![knowledge::search(app, project, t, cx)];
    col.extend(knowledge::list(app, project, t, cx));
    col
}

// ---- files ------------------------------------------------------------------

fn files(app: &mut Shell, _project: &str, t: &Theme, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let Some(p) = app.state.selected_project().cloned() else {
        return vec![];
    };
    let repos = p.repositories();
    let rows = app.state.file_rows(&p.id);
    let changed_only = app.state.files_changed_only;
    let selected = app.state.files_selected.clone();
    let changed_count: usize = repos.iter().filter_map(|r| app.state.files.repos.get(r)).map(|rf| filetree::changed_map(rf.status.as_ref()).len()).sum();
    let header: SharedString = strings::count("n.repositories", repos.len() as u64, "repository", "repositories").into();
    let mut col: Vec<AnyElement> = vec![
        div().flex().items_center().gap_2().px_1().pb_1()
            .child(muted(strings::t("rail.project_root"), t))
            .child(muted(header, t).text_size(px(11.5)))
            .child(div().flex_1())
            .child(
                div().id("changed-only").debug_selector(|| "changed-only".to_owned()).flex().items_center().gap_1().px_2().py(px(2.)).rounded_full().cursor_pointer()
                    .bg(if changed_only { t.tint(t.accent, 0.14) } else { t.panel })
                    .hover(|s| s.bg(t.tint(t.accent, 0.1)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::FilesChangedOnly(!this.state.files_changed_only), cx)))
                    .child(label(strings::t("rail.changed_only"), px_size(11.5), if changed_only { t.accent } else { t.muted }).font_weight(FontWeight::MEDIUM))
                    .children((changed_only && changed_count > 0).then(|| label(changed_count.to_string(), px_size(11.), t.accent))),
            ).into_any_element(),
    ];
    let mut index = 1usize;
    let mut selected_index = None;
    let mut i = 0usize;
    while i < rows.len() {
        let repo = rows[i].repo.clone();
        let group: Vec<&TreeRow> = rows[i..].iter().take_while(|r| r.repo == repo).collect();
        i += group.len();
        // The project root's own entries have no repository row of their own: they sit at
        // the top, before the repository groups.
        if repo.is_empty() {
            for row in group {
                let on = selected.as_ref().is_some_and(|(r, p)| r.is_empty() && *p == row.path);
                if on {
                    selected_index = Some(index);
                }
                index += 1;
                col.push(tree_row(row, on, t, cx, &p.id).into_any_element());
            }
            continue;
        }
        let rf = app.state.files.repos.get(&repo);
        let branch: SharedString = rf.and_then(|r| r.status.as_ref()).and_then(|s| s.branch.clone()).unwrap_or_default().into();
        let repo_changed = rf.map(|r| filetree::changed_map(r.status.as_ref()).len()).unwrap_or(0);
        let error = rf.and_then(|r| r.status_error.clone());
        for (j, row) in group.iter().enumerate() {
            let on = selected.as_ref().is_some_and(|(r, p)| *r == row.repo && *p == row.path);
            if on {
                selected_index = Some(index);
            }
            index += 1;
            col.push(if j == 0 {
                repo_header(row, &branch, repo_changed, changed_only, on, t, cx, &p.id, error.as_deref()).into_any_element()
            } else {
                tree_row(row, on, t, cx, &p.id).into_any_element()
            });
        }
    }
    app.rail_selected_index = selected_index;
    col.push(div().mt_2().px_1().child(label(strings::t("rail.files_keys"), px_size(11.), fade(t.muted, 0.8))).into_any_element());
    col
}

/// The chevron of a directory: turned when it is open.
fn chevron(open: bool, t: &Theme, id: &'static str) -> impl IntoElement {
    let rest = if open { std::f32::consts::FRAC_PI_2 } else { 0.0 };
    svg().path("icons/chevron.svg").size(px(10.)).text_color(t.muted).with_animation(id, Animation::new(std::time::Duration::from_millis(120)).with_easing(ease), move |svg, delta| svg.with_transformation(Transformation::rotate(radians(rest * delta))))
}

fn ease(delta: f32) -> f32 {
    1.0 - (1.0 - delta).powi(3)
}

/// The badge of a repository: how many files changed, in the accent; nothing at zero. It is
/// a control of its own: a click switches the tree to Changed only, so the files behind the
/// count can be found.
fn change_badge(n: usize, t: &Theme) -> Option<Div> {
    (n > 0).then(|| {
        div().flex_shrink_0().min_w(px(20.)).h(px(18.)).px_1().rounded_full().bg(t.tint(t.accent, 0.16)).text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.accent).flex().items_center().justify_center().child(record::wrap(SharedString::from(n.to_string()), SharedString::from(n.to_string())))
    })
}

/// The row of a repository: chevron, name, branch, the badge of changed files. It is a header
/// of its own: no indent, its own background, a gap above it, so it reads a level above the
/// tree it holds. Its badge is the way into Changed only.
fn repo_header(row: &TreeRow, branch: &SharedString, changed: usize, changed_only: bool, selected: bool, t: &Theme, cx: &mut Context<Shell>, project: &str, error: Option<&str>) -> Stateful<Div> {
    let p = project.to_owned();
    let repo = row.repo.clone();
    let id_repo = row.repo.clone();
    let badge_repo = row.repo.clone();
    let bg = if selected { t.tint(t.accent, 0.14) } else { t.panel };
    let mut head = div()
        .id(ElementId::Name(format!("repo-{}", row.repo).into()))
        .debug_selector(move || format!("repo-{id_repo}"))
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .mt(px(12.))
        .mb(px(2.))
        .px(px(6.))
        .py(px(5.))
        .rounded_md()
        .border_1()
        .border_color(t.line)
        .cursor_pointer()
        .bg(bg)
        .hover(|s| s.bg(t.tint(t.accent, 0.1)))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleDir(p.clone(), repo.clone(), String::new()), cx)))
        .child(chevron(row.open, t, "repo-chevron"))
        .child(label(row.name.clone(), px_size(13.), t.text).font_weight(FontWeight::SEMIBOLD))
        .child(mono(branch.clone()).text_size(px(11.5)).text_color(t.muted))
        .children(error.map(|e| label(strings::t("rail.folder_unreadable"), px_size(11.5), t.muted)))
        .child(div().flex_1())
        .children(change_badge(changed, t).map(move |badge| {
            let repo = badge_repo.clone();
            div()
                .id(ElementId::Name(format!("badge-{}", repo).into()))
                .debug_selector(move || format!("badge-{repo}"))
                .flex_shrink_0()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.dispatch(Msg::FilesChangedOnly(true), cx);
                }))
                .child(badge)
        }));
    if changed_only && changed == 0 && error.is_none() {
        head = head.child(label(strings::t("task.no_changes"), px_size(11.5), t.muted));
    }
    head
}

/// The indentation of a row: one guide per level, each a hairline at the level's edge.
fn guides(depth: usize, t: &Theme) -> impl IntoElement {
    div().flex().flex_shrink_0().h_full().children((1..depth).map(|_| div().w(px(14.)).flex_shrink_0().h_full().border_l_1().border_color(fade(t.line, 0.7))))
}

/// One row under a repository: a directory with a turning chevron and a bold name, tinted
/// amber when a changed file sits under it; or a file in monospace with its change marker.
/// The rows sit one step in from the repository's header, which is the level above them.
fn tree_row(row: &TreeRow, selected: bool, t: &Theme, cx: &mut Context<Shell>, project: &str) -> Stateful<Div> {
    let p = project.to_owned();
    let repo = row.repo.clone();
    let path = row.path.clone();
    let repo_sel = row.repo.clone();
    let path_sel = row.path.clone();
    let id: &'static str = Box::leak(format!("chev-{}-{}", row.repo, row.path).into_boxed_str());
    let dir = row.dir;
    let name = row.name.clone();
    // A row below a repository's header is indented one step; the project root's own rows
    // start at the edge.
    let indent = if row.repo.is_empty() || row.path.is_empty() { 0.0 } else { 14.0 };
    // A folder on the path to a change is amber, so the badge can be followed down.
    let colour = if row.tinted { t.warn } else if dir { t.text } else { fade(t.text, 0.9) };
    let name_label = label(name.clone(), px_size(12.5), colour).whitespace_nowrap();
    let name_label = if dir { name_label.font_weight(FontWeight::SEMIBOLD) } else { name_label.font_family("Menlo").font_weight(FontWeight::NORMAL) };
    div()
        .id(ElementId::Name(format!("{}-{}-{}", if dir { "dir" } else { "file" }, row.repo, row.path).into()))
        .debug_selector(move || format!("{}-{repo_sel}-{path_sel}", if dir { "dir" } else { "file" }))
        .min_w(px(34.0 + indent + row.depth as f32 * 14.0 + row.name.chars().count() as f32 * 7.6 + if row.status.is_some() { 18.0 } else { 0.0 }))
        .flex()
        .items_center()
        .gap_2()
        .pl(px(6. + indent))
        .pr(px(6.))
        .py(px(2.5))
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(t.panel))
        .bg(if selected { t.panel } else { gpui::transparent_black() })
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.dispatch(Msg::ToggleDir(p.clone(), repo.clone(), path.clone()), cx);
            if !dir {
                this.dispatch(Msg::OpenTab(p.clone(), CentreTab::File { repo: repo.clone(), path: path.clone() }), cx);
            }
        }))
        .child(guides(row.depth, t))
        .child(div().w(px(12.)).flex_shrink_0().flex().justify_center().children(row.dir.then(|| chevron(row.open, t, id))))
        .child(name_label)
        .children(row.link.then(|| label("→", px_size(11.), t.muted).font_family("Menlo")))
        .children(row.status.map(|c| label(c.to_string(), px_size(11.), t.accent).font_family("Menlo").font_weight(FontWeight::SEMIBOLD)))
}

/// The centre tab with a file's content.
pub fn render_file_tab(app: &mut Shell, project: &str, repo: &str, path: &str, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    let key = CentreTab::File { repo: repo.to_owned(), path: path.to_owned() }.key();
    let project2 = project.to_owned();
    let repo2 = repo.to_owned();
    let path2 = path.to_owned();
    let (loading, ok) = match app.state.files.tabs.get(&key) {
        Some(tab) => (tab.loading, matches!(tab.content, Ok(ref text) if !text.is_empty())),
        None => (true, false),
    };
    let body = match app.state.files.tabs.get(&key) {
        None => div().id("file-loading").child(label(strings::t("rail.loading"), px_size(13.), t.muted)).into_any_element(),
        Some(tab) if tab.loading => div().id("file-loading").child(label(strings::t("rail.loading"), px_size(13.), t.muted)).into_any_element(),
        Some(tab) => match &tab.content {
            Ok(text) if is_markdown_path(path) => {
                let cut = previews::cut(text, previews::TEXT_LINES);
                let more = cut.more;
                div()
                .id("file-body")
                .debug_selector(|| "file-body".to_owned())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(20.))
                .py_3()
                .flex()
                .items_start()
                .justify_center()
                .child(div().flex().flex_col().gap_2().w(px(760.)).max_w_full().min_w_0().children(crate::ui::markdown::render(&crate::markdown::parse(cut.shown), 14., t.text, None, &t, app, window, cx, &key.replace([':', '/', '.'], "-"))).children(cut_line(more, &t)))
                .into_any_element()
            }
            Ok(text) => {
                let cut = previews::cut(text, previews::TEXT_LINES);
                let more = cut.more;
                div().id("file-body").debug_selector(|| "file-body".to_owned()).flex_1().min_h_0().overflow_y_scroll().px(px(20.)).py_3().flex().flex_col().gap_2().child(div().font_family("Menlo").text_size(px(12.5)).line_height(px(19.)).child(label(cut.shown.to_owned(), px_size(12.5), t.text))).children(cut_line(more, &t)).into_any_element()
            }
            Err(e) if is_picture_path(path) => file_picture_body(app, project, repo, path, &t, cx),
            Err(e) => {
                let notice = notice_word(e);
                let absolute = app.state.project(project).and_then(|p| file_absolute(&p.workspace, &p.repositories(), repo, path));
                let thumb = absolute.as_deref().map(|path| app.preview(path, cx)).unwrap_or_default();
                let scale = app.pictures.scale();
                let picture = thumb.image.map(|image| {
                    let size = image.size(0);
                    (image, size.width.0 as f32 / scale, size.height.0 as f32 / scale)
                });
                let name = path.rsplit('/').next().unwrap_or(path).to_owned();
                let sent = crate::sent::SentFile { name: name.clone(), ..Default::default() };
                div().id("file-card").debug_selector(|| "file-card".to_owned()).p_5().flex().flex_col().gap_2().child(label(notice, px_size(13.), t.muted)).child(crate::ui::filecard::card(crate::ui::filecard::Card { key: format!("{}:{}:{}", project, repo, path), name, badge: sent.badge(), kind: Some(crate::ui::filecard::kind_word(sent.kind())), size: thumb.size.map(crate::strings::big).unwrap_or_default(), note: None, path: absolute.clone(), view: None, hint: Some(strings::t("file.no_viewer").to_owned()), copied: absolute.is_some() && app.copied_path.as_ref().is_some_and(|(p, at)| p == absolute.as_ref().unwrap() && now_ms() - at < crate::ui::chat::FLASH_MS), picture, message: thumb.message }, &t, cx))
            }
            .into_any_element()
        },
    };
    let branch: SharedString = app.state.files.repos.get(repo).and_then(|r| r.status.as_ref()).and_then(|s| s.branch.clone()).unwrap_or_default().into();
    let repo_label: SharedString = if repo.is_empty() { strings::t("file.project_root").into() } else { repo.to_owned().into() };
    div().size_full().flex().flex_col().min_h_0().child(div().flex().items_center().gap_3().px(px(20.)).py_2().border_b_1().border_color(t.line).flex_shrink_0().child(label(path.to_owned(), px_size(13.), t.text)).child(muted(repo_label, &t)).children((!branch.is_empty()).then(|| mono(branch).text_color(t.muted))).child(div().ml_auto()).child(div().id("file-reload").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ReloadFile(project2.clone(), repo2.clone(), path2.clone()), cx))).child(button(strings::t("file.reload"), &t)))
                .children((!loading && ok).then(|| {
                    let word = flash_word(app, Source::File);
                    div().id("file-copy").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.write_clipboard(Some(Source::File), cx))).child(button(word, &t))
                }))).child(body).into_any_element()
}

fn file_picture_body(app: &mut Shell, project: &str, repo: &str, path: &str, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let unreadable = app.pictures.unreadable(&crate::ui::app::pictures::file_key(project, repo), path);
    let image = app.file_picture(project, repo, path, crate::ui::app::pictures::FILE_HEIGHT, cx);
    let source = PictureSource::File { project: project.to_owned(), repo: repo.to_owned(), path: path.to_owned() };
    match image {
        Some(image) => {
            let size = image.size(0);
            let height = crate::ui::app::pictures::FILE_HEIGHT as f32;
            let width = (size.width.0 as f32 / size.height.0 as f32 * height).min(720.);
            div().id("file-picture").debug_selector(|| "file-picture".to_owned()).flex_1().min_h_0().overflow_y_scroll().p_5().flex().items_start().justify_center()
                .child(div().id("file-picture-open").debug_selector(|| "file-picture-open".to_owned()).cursor_pointer().rounded_md().border_1().border_color(t.line).overflow_hidden().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::OpenPicture(source.clone()), cx))).child(img(image).w(px(width)).h(px(height)).object_fit(ObjectFit::Contain)))
                .into_any_element()
        }
        None => div().id("file-picture").debug_selector(|| "file-picture".to_owned()).p_5().child(label(if unreadable { strings::t("file.picture_failed") } else { strings::t("rail.loading") }, px_size(13.), t.muted)).into_any_element(),
    }
}

fn cut_line(more: usize, t: &Theme) -> Option<AnyElement> {
    (more > 0).then(|| div().debug_selector(|| "file-cut".to_owned()).child(label(strings::count("file.text_cut", more as u64, "line", "lines"), px_size(12.5), t.muted)).child(crate::ui::filecard::marked("file-cut".to_owned())).into_any_element())
}

fn notice_word(e: &str) -> &'static str {
    if e.contains("file-binary") {
        strings::t("rail.binary")
    } else if e.contains("file-too-large") {
        strings::t("rail.too_large")
    } else {
        strings::t("rail.unreadable")
    }
}

fn px_size(v: f32) -> Pixels {
    px(v)
}

/// The word a Copy control shows: "Copied" for a moment after it was used.
pub fn flash_word(app: &Shell, source: Source) -> &'static str {
    strings::t(if app.copied_flash.is_some_and(|(s, at)| s == source && now_ms() - at < crate::ui::chat::FLASH_MS) { "copy.copied" } else { "copy.copy" })
}
