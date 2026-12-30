//! Every part comes from `kit` (the scale, the verdict band, the metric line, the tab bar,
//! the needs card, the finding row, the panel and the buttons), so this screen agrees with
//! the ones added beside it.

use std::collections::BTreeSet;

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::bot;
use crate::botlook;
use crate::copy::Source;
use crate::diff;
use crate::live;
use crate::model::{Activity, ChangeSummary, LiveRound, Outcome, Task, Value};
use crate::review::{self, AgentWait, Finding, Review};
use crate::state::*;
use crate::strings;
use crate::taskpane::{self, TaskPane};
use crate::taskactions::{self, TaskAction};
use crate::timeline::{Step, StepState, Timeline, Tone};
use crate::ui::app::Shell;
use crate::ui::kit::{self, LINE_BODY, LINE_SMALL, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TYPE_BODY, TYPE_SMALL, TYPE_TITLE};
use crate::ui::markdown;
use crate::ui::rail;
use crate::ui::record;
use crate::ui::selection;
use crate::ui::theme::Theme;

mod changes;
mod usage;

use self::changes::changes_section;
use self::usage::usage_rows;

pub fn render(app: &mut Shell, _project: &str, id: &str, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    let tt = app.state.task_tabs.get(id).cloned().unwrap_or_default();
    app.detail_selection.borrow_mut().begin_frame();
    // The task as known: the list's row merged with the tab's detail; a tab opened before
    // the list arrived draws from the detail alone, and says so while neither is there.
    let Some(task) = app.state.task(id).or_else(|| tt.detail.as_ref().map(|d| d.task.clone())) else {
        app.detail_selection.borrow_mut().clear();
        let word = if tt.loading || tt.error.is_none() { strings::t("rail.loading") } else { strings::t("centre.empty") };
        return div().size_full().flex().items_center().justify_center().child(kit::body(word, t.muted)).into_any_element();
    };
    let header_doc = std::rc::Rc::new(std::cell::RefCell::new(crate::selection::task_header(&task.title, &task.id)));
    let header_version = crate::selection::header_hash(&task.title, &task.id);
    app.detail_selection.borrow_mut().set_document(header_doc, header_version);
    let header_ui = app.detail_selection.clone();

    // Whether the task page offers its "⋯": hand the task to one of the project's bots, or
    // take it back. Both need the control plane's hand-over call (`PATCH /v1/tasks/{id}`):
    // a server without it shows no such control at all, and says nothing about the gap.
    let hand_over = app.state.owner_change == Some(true) && app.state.bots_supported(&task.project);
    let changes = task.approval.clone().map(|a| a.changes).unwrap_or_default();
    let checks = task.approval.clone().map(|a| a.verifications).unwrap_or_default();
    let review = tt.detail.as_ref().and_then(|d| d.review.clone());
    let waiting = taskactions::waiting(&task);
    let reason = tt.reason();
    // The agent itself stopped with questions: those are answered before the review can be
    // judged, so they are said first and the questions come in the needs-you card. One
    // question is as much a stop as three: the block is shown for any question at all.
    let agent: Option<AgentWait> = waiting.then(|| reason.clone()).flatten().map(|r| review::agent_wait(&r)).filter(|w| !w.questions.is_empty());
    // The round that is running now, as the view last read it; its times count on from the
    // moment the row arrived.
    let live = (task.outcome() == Outcome::Working).then(|| task.live.clone()).flatten();
    let now = now_ms();
    let cost = live.as_ref().map(|l| crate::cost::with_live(crate::cost::of(&task, &tt.activities, now), Some(l))).unwrap_or_else(|| crate::cost::of(&task, &tt.activities, now));
    let pane = tt.pane(&task, reason.as_deref());
    let tl = Timeline::of(&tt.activities, &task);
    let wrong = review.as_ref().is_some_and(Review::has_blocking) || taskpane::ChecksValue::of(&checks).is_some_and(|v| v.failed > 0);
    let attention = matches!(task.outcome(), Outcome::WaitingForYou | Outcome::Stopped) || task.resuming.is_some() || wrong;
    let (segments, glyph_colour, glyph) = standing_segments(&task, &tl, &tt.activities, reason.as_deref(), review.as_ref(), agent.as_ref(), live.as_ref(), &checks, &t);
    let looks = app.state.bot_looks(&task.project);
    let owner = bot::owner(&task).map(|name| (name.to_owned(), looks.get(name).copied().unwrap_or_else(|| botlook::of_name(name))));

    // ---- the verdict band: one row on the grid ----
    let (_, band_top) = kit::band_metrics(attention);
    let mark: AnyElement = owner
        .as_ref()
        .map(|(_, look)| kit::bot_avatar(*look, &t).into_any_element())
        .unwrap_or_else(|| kit::status_glyph(glyph_colour, glyph).into_any_element());
    let glyph_slot = div().debug_selector(|| "task-mark".to_owned()).flex_shrink_0().mt(band_top).child(mark);
    let mut column = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .pt(band_top)
        .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
            let hit = this.detail_selection.borrow().hit(e.position);
            if let Some(point) = hit {
                if e.click_count >= 2 {
                    this.detail_selection.borrow_mut().select_word(point);
                } else {
                    this.detail_selection.borrow_mut().begin(point);
                }
                cx.notify();
            }
        }))
        .child(
            div()
                .flex()
                .items_start()
                .gap(SPACE_3)
                .flex_shrink_0()
                .child(state_line(&segments, &t))
                .child(div().flex_shrink_0().h(kit::LINE_TITLE).flex().items_center().child(actions(id, &task, agent.is_some(), tt.deciding, hand_over, &t, cx))),
        )
        .child(div().flex_shrink_0().h(SPACE_1))
        .child(
            div()
                .debug_selector(|| "task-title".to_owned())
                .w_full()
                .min_w(px(96.))
                .child(selection::selectable_wrapped(
                    &header_ui,
                    0,
                    task.title.clone(),
                    f32::from(TYPE_BODY),
                    f32::from(LINE_BODY),
                    Some(FontWeight::SEMIBOLD),
                    kit::body(task.title.clone(), t.text).font_weight(FontWeight::SEMIBOLD).min_w_0().whitespace_normal(),
                )),
        )
        .child(div().flex_shrink_0().h(px(2.)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_2)
                .min_w_0()
                .child(
                    div()
                        .debug_selector(|| "task-id".to_owned())
                        .flex_shrink_0()
                        .child(selection::selectable_line(&header_ui, 1, task.id.clone(), f32::from(TYPE_SMALL), f32::from(LINE_SMALL), Some("Menlo".into()), None, kit::mono(task.id.clone(), TYPE_SMALL, t.muted))),
                )
                .children(owner.map(|(name, look)| {
                    div()
                        .debug_selector(|| "task-owner".to_owned())
                        .child(kit::bot_named(look, strings::tf("bot.mark_name", &[("name", &name)]), TYPE_SMALL, &t).font_weight(FontWeight::SEMIBOLD))
                })),
        );
    if attention {
        let figures = if task.is_merge() { merge_metrics_line(&task, &t) } else { metrics_line(app, &task, &tt.activities, cost.clone(), live.as_ref(), &t) };
        column = column.child(div().flex_shrink_0().h(SPACE_2)).child(figures);
    }
    let verdict = kit::verdict_band(attention, &t)
        .id("task-verdict")
        .debug_selector(|| "task-verdict".to_owned())
        .child(glyph_slot)
        .child(column);

    let mut screen = div()
        .size_full()
        .flex()
        .flex_col()
        .min_h_0()
        .debug_selector(|| "task-screen".to_owned())
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            let dragging = this.detail_selection.borrow().dragging;
            if !dragging {
                return;
            }
            let hit = this.detail_selection.borrow().hit(e.position);
            if let Some(point) = hit {
                this.detail_selection.borrow_mut().extend(point);
                cx.notify();
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
            this.detail_selection.borrow_mut().end();
            cx.notify();
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
            this.detail_selection.borrow_mut().end();
            cx.notify();
        }))
        .child(verdict);
    if !task.prs.is_empty() {
        screen = screen.child(pr_section(&task, &t, cx)).child(div().flex_shrink_0().h(SPACE_3));
    }
    // The needs-you card stays between the band and the tab bar, never inside a pane.
    if let Some(needs) = needs_section(id, review.as_ref(), agent.as_ref(), &checks, &tt, &t, cx) {
        screen = screen.child(div().flex_shrink_0().pl(kit::BAND_TEXT_LEFT).pr(SPACE_4).pt(SPACE_3).child(needs));
        screen = screen.child(div().flex_shrink_0().h(SPACE_2));
    } else {
        screen = screen.child(div().flex_shrink_0().h(SPACE_3));
    }
    let warnings: &[String] = match tt.detail.as_ref() {
        Some(d) => d.task.warnings.as_slice(),
        None => task.warnings.as_slice(),
    };
    if !warnings.is_empty() {
        screen = screen.child(warnings_line(warnings, &t)).child(div().flex_shrink_0().h(SPACE_2));
    }
    screen = screen.child(tab_bar(id, &task, &changes, &checks, review.as_ref(), &tt, live.as_ref(), agent.as_ref(), pane, &t, cx));

    // The pane under the bar: the only part that scrolls, and each pane starts at its top
    // (its element id names the pane, so a switch is a fresh scroll).
    let mut body = div()
        .id(ElementId::Name(format!("task-body-{}", pane.tab_id()).into()))
        .debug_selector(|| "task-body".to_owned())
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .flex()
        .flex_col();
    if let Some(e) = tt.error.clone() {
        body = body.child(div().pl(kit::BAND_TEXT_LEFT).pr(SPACE_4).pt(SPACE_3).child(kit::body(e, t.bad).whitespace_normal()));
    }
    body = body.child(pane_view(app, id, &task, pane, &changes, &checks, review.as_ref(), &tt, live.as_ref(), &t, window, cx));
    screen.id("task-screen").debug_selector(|| "task-screen".to_owned()).child(body).into_any_element()
}


fn pr_section(task: &Task, t: &Theme, cx: &mut Context<Shell>) -> impl IntoElement {
    let mut col = div()
        .debug_selector(|| "task-pr-section".to_owned())
        .flex_shrink_0()
        .flex()
        .flex_col()
        .pl(kit::BAND_TEXT_LEFT)
        .pr(SPACE_4)
        .pt(SPACE_2);
    col = col.child(kit::body(strings::t("task.pr_section"), t.text).font_weight(FontWeight::SEMIBOLD));
    for (idx, pr) in task.prs.iter().enumerate() {
        let merged = pr.state.eq_ignore_ascii_case("MERGED");
        let fg = if merged { t.muted } else { t.text };
        let url = pr.url.clone();
        let copy_url = pr.url.clone();
        let ci = if pr.ci_state.is_empty() { "-".to_owned() } else { pr.ci_state.clone() };
        let rs = if pr.review_state.is_empty() { "-".to_owned() } else { pr.review_state.clone() };
        let status = strings::tf("task.pr_status_line", &[("ci", &ci), ("review", &rs)]);
        let open_sel = format!("task-pr-open-{}", pr.repo);
        let copy_sel = format!("task-pr-detail-copy-{}", pr.repo);
        let row_sel = format!("task-pr-row-{}", pr.repo);
        let open_id = format!("task-pr-open-el-{}-{idx}", task.id);
        let copy_id = format!("task-pr-copy-el-{}-{idx}", task.id);
        col = col.child(
            div()
                .id(ElementId::Name(format!("task-pr-row-el-{}-{idx}", task.id).into()))
                .debug_selector(move || row_sel.clone())
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(2.))
                .child(kit::body(pr.repo.clone(), fg))
                .child(
                    div()
                        .id(ElementId::Name(open_id.into()))
                        .debug_selector(move || open_sel.clone())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.dispatch(Msg::OpenExternal(url.clone()), cx);
                        }))
                        .child(kit::body(strings::tf("task.pr_open_label", &[("n", &pr.number.to_string())]), if merged { t.muted } else { t.accent })),
                )
                .child(kit::small(status, t.muted))
                .children(merged.then(|| kit::small(strings::t("task.pr_merged"), t.muted)))
                .child(
                    div()
                        .id(ElementId::Name(copy_id.into()))
                        .debug_selector(move || copy_sel.clone())
                        .cursor_pointer()
                        .px(px(4.))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()));
                        }))
                        .child(kit::small(strings::t("task.pr_copy"), t.muted)),
                ),
        );
    }
    col
}

fn warnings_line(warnings: &[String], t: &Theme) -> impl IntoElement {
    div()
        .debug_selector(|| "task-warnings".to_owned())
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(SPACE_1)
        .pl(kit::BAND_TEXT_LEFT)
        .pr(SPACE_4)
        .children(warnings.iter().map(|w| div().debug_selector(|| "task-warning".to_owned()).child(kit::body(w.clone(), t.warn).whitespace_normal())))
}

// ---- the tab bar and the four panes -----------------------------------------

/// The tab bar under the needs-you card: four tabs, each with the number it carries. The
/// checks tab's tooltip names the first check that failed.
#[allow(clippy::too_many_arguments)]
fn tab_bar(id: &str, task: &Task, changes: &[ChangeSummary], checks: &[Value], review: Option<&Review>, tt: &TaskTab, live: Option<&LiveRound>, agent: Option<&AgentWait>, current: TaskPane, t: &Theme, cx: &mut Context<Shell>) -> Stateful<Div> {
    let checks_value = taskpane::ChecksValue::of(checks);
    let mut bar = kit::tab_bar(t);
    for pane in TaskPane::ALL {
        let values = match pane {
            TaskPane::Spec => taskpane::questions(agent.map_or(0, |w| w.questions.len())).map(|w| vec![kit::TabValue { text: w.into(), colour: t.bad }]).unwrap_or_default(),
            TaskPane::Changes => taskpane::ChangesValue::of(changes)
                .map(|v| {
                    v.parts()
                        .into_iter()
                        .map(|(text, tone)| kit::TabValue { text: text.into(), colour: value_colour(tone, t) })
                        .collect()
                })
                .unwrap_or_default(),
            TaskPane::Checks => checks_value
                .as_ref()
                .map(|v| {
                    v.parts()
                        .into_iter()
                        .map(|(text, tone)| kit::TabValue { text: text.into(), colour: value_colour(tone, t) })
                        .collect()
                })
                .unwrap_or_default(),
            TaskPane::Steps => taskpane::StepsValue::of(task, &tt.activities, live, review)
                .map(|v| vec![kit::TabValue { text: v.words().into(), colour: value_colour(v.tone(), t) }])
                .unwrap_or_default(),
        };
        let task_id = id.to_owned();
        let mut tab = kit::tab(pane.tab_id(), strings::t(pane.label_id()), values, pane == current, t)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::SelectTaskTab(task_id.clone(), pane), cx)));
        if pane == TaskPane::Checks {
            if let Some(first) = checks_value.as_ref().and_then(|v| v.first_failed.clone()) {
                tab = tab.tooltip(move |_, cx| kit::tip(first.clone(), cx));
            }
        }
        bar = bar.child(tab);
    }
    bar
}

/// A 1 px mark at the pane's top left, so a real-event test can ask which pane the frame
/// drew (a debug selector forgets nothing: an absent id may still answer with the last
/// bounds it had; `record::mark` is written only by the frame that paints it).
fn pane_marker(pane: TaskPane) -> impl IntoElement {
    let name = format!("pane-{}", pane.tab_id());
    canvas(|_, _, _| (), move |bounds, _, _, _| record::mark(name.clone(), bounds)).absolute().top(px(0.)).left(px(0.)).size(px(1.))
}

fn value_colour(tone: taskpane::ValueTone, t: &Theme) -> Hsla {
    match tone {
        taskpane::ValueTone::Muted => t.muted,
        taskpane::ValueTone::Ok => t.ok,
        taskpane::ValueTone::Bad => t.bad,
        taskpane::ValueTone::Warn => t.warn,
    }
}

#[allow(clippy::too_many_arguments)]
fn pane_view(app: &mut Shell, id: &str, task: &Task, pane: TaskPane, changes: &[ChangeSummary], checks: &[Value], review: Option<&Review>, tt: &TaskTab, live: Option<&LiveRound>, t: &Theme, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let content = div().w_full().flex().flex_col().gap(SPACE_2).pl(kit::BAND_TEXT_LEFT).pr(SPACE_4).pt(SPACE_3).pb(SPACE_4);
    match pane {
        TaskPane::Spec => {
            let mut col = content;
            if !task.desc.trim().is_empty() {
                col = col
                    .child(kit::group_header("task-description", strings::t("task.description"), None, None, &t))
                    .children(markdown::render(&crate::markdown::parse(&task.desc), f32::from(TYPE_BODY), t.muted, None, t, app, window, cx, "task-desc"));
            }
            let notes = tt.detail.as_ref().map(|d| d.notes.as_slice()).unwrap_or(&[]);
            if !notes.is_empty() {
                col = col
                    .child(kit::group_header("task-notes", strings::t("task.notes"), None, None, &t))
                    .child(kit::small(strings::t("task.notes_hint"), t.muted).whitespace_normal())
                    .children(notes.iter().map(|n| {
                        div()
                            .debug_selector(|| "task-note".to_owned())
                            .flex()
                            .flex_col()
                            .gap(SPACE_1)
                            .child(kit::small(n.attribution(), t.muted))
                            .child(kit::body(n.text.clone(), t.text).whitespace_normal())
                    }));
            }
            col.id(TaskPane::Spec.pane_id()).debug_selector(|| TaskPane::Spec.pane_id().to_owned()).child(pane_marker(TaskPane::Spec)).into_any_element()
        }
        TaskPane::Changes => div()
            .id(TaskPane::Changes.pane_id())
            .debug_selector(|| TaskPane::Changes.pane_id().to_owned())
            .w_full()
            .pl(kit::BAND_TEXT_LEFT)
            .pr(SPACE_4)
            .pt(SPACE_3)
            .pb(SPACE_4)
            .child(pane_marker(TaskPane::Changes))
            .child(changes_section(app, id, task, changes, tt, t, cx))
            .into_any_element(),
        TaskPane::Checks => checks_pane(id, checks, tt, t, cx).into_any_element(),
        TaskPane::Steps => steps_pane(task, &tt.activities, tt.usage.as_ref(), live, review, t).into_any_element(),
    }
}

fn review_records(review: Option<&Review>, activities: &[Activity], now: i64, t: &Theme) -> Option<AnyElement> {
    let rounds = review.map(|r| review::record(r, activities)).unwrap_or_default();
    if rounds.is_empty() {
        return None;
    }
    let mut col = div().debug_selector(|| "task-review".to_owned()).flex().flex_col().gap(SPACE_2).child(kit::group_header("task-review", strings::t("task.review"), None, None, t));
    for (i, r) in rounds.iter().enumerate() {
        col = col.child(record_round(i, r, now, t));
    }
    Some(col.into_any_element())
}

fn record_round(i: usize, r: &review::RoundRecord, now: i64, t: &Theme) -> AnyElement {
    let status = r.status.as_deref().map(review::round_status).or_else(|| r.runs().then(|| strings::t("step.running").to_owned())).filter(|s| !s.is_empty());
    let status_colour = match r.status.as_deref().map(str::trim) {
        Some("done") => t.ok,
        Some(s) if !s.is_empty() => t.bad,
        None if r.runs() => tone_colour(Tone::Running, t),
        _ => t.muted,
    };
    let mut head = div()
        .flex()
        .items_center()
        .gap(SPACE_2)
        .px(SPACE_3)
        .py(SPACE_2)
        .border_b_1()
        .border_color(t.line)
        .child(kit::body(strings::tf("review.record.round", &[("n", &r.round.to_string())]), t.text).font_weight(FontWeight::SEMIBOLD))
        .children(status.map(|s| kit::small(s, status_colour).flex_shrink_0()))
        .child(div().flex_1());
    if !r.runs() {
        head = head
            .child(kit::small(strings::count("review.n_blocking", r.blocking as u64, "blocking", "blocking"), if r.blocking > 0 { t.bad } else { t.muted }).flex_shrink_0())
            .child(kit::small("·", t.muted).flex_shrink_0())
            .child(kit::small(strings::tf("review.record.n_non_blocking", &[("n", &r.non_blocking.to_string())]), t.muted).flex_shrink_0());
    }
    let figures = if r.runs() {
        r.since().map(|since| {
            div()
                .flex()
                .items_center()
                .gap(SPACE_2)
                .px(SPACE_3)
                .pt(SPACE_2)
                .child(kit::small(strings::tf("review.record.running_since", &[("time", &since)]), status_colour).font_weight(FontWeight::SEMIBOLD))
                .children(r.elapsed(now).map(|s| kit::mono(strings::tf("review.record.running_for", &[("time", &strings::duration(s))]), TYPE_SMALL, t.muted).flex_shrink_0()))
        })
    } else if r.stopped() {
        r.elapsed(now).map(|s| div().px(SPACE_3).pt(SPACE_2).child(kit::mono(strings::tf("review.record.ran_for", &[("time", &strings::duration(s))]), TYPE_SMALL, t.muted).flex_shrink_0()))
    } else {
        (r.requests.is_some() || r.elapsed_s.is_some()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(SPACE_2)
                .px(SPACE_3)
                .pt(SPACE_2)
                .child(kit::small(strings::t("review.record.ran"), t.muted).font_weight(FontWeight::SEMIBOLD))
                .children(r.requests.map(|n| kit::mono(strings::count("review.n_requests", n.max(0) as u64, "request", "requests"), TYPE_SMALL, t.text).flex_shrink_0()))
                .children(r.elapsed_s.map(|s| kit::mono(strings::duration(s), TYPE_SMALL, t.text).flex_shrink_0()))
        })
    };
    let why = r.stopped().then(|| r.stopped_why()).flatten().map(|w| div().debug_selector(move || "review-stopped-why".to_owned()).px(SPACE_3).pt(SPACE_2).child(kit::body(w, t.bad).whitespace_normal()));
    let closing = (!r.summary.is_empty() && !r.stopped()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_1)
            .px(SPACE_3)
            .pt(SPACE_2)
            .child(kit::small(strings::t("review.record.closing"), t.muted).font_weight(FontWeight::SEMIBOLD))
            .child(kit::body(r.summary.clone(), t.text).whitespace_normal())
    });
    let mut col = div()
        .id(ElementId::Name(format!("review-round-{i}").into()))
        .debug_selector(move || format!("review-round-{i}"))
        .flex()
        .flex_col()
        .pb(SPACE_2)
        .child(head)
        .children(figures)
        .children(why)
        .children(closing);
    if r.finished() && r.nothing_found() {
        col = col.child(div().px(SPACE_3).pt(SPACE_2).child(kit::body(strings::t("review.record.no_findings"), t.muted)));
    }
    for (n, f) in r.findings.iter().enumerate() {
        col = col.child(record_finding(i, n, f, t));
    }
    for (n, note) in r.notes.iter().enumerate() {
        col = col.child(record_note(i, n, note, t));
    }
    kit::panel(t).child(col).into_any_element()
}

fn record_finding(round: usize, n: usize, f: &Finding, t: &Theme) -> AnyElement {
    let colour = if f.blocking { t.bad } else { t.muted };
    let kind = if f.blocking { strings::t("review.blocking_mark") } else { strings::t("review.record.non_blocking") };
    let line = div()
        .flex()
        .items_start()
        .gap(SPACE_2)
        .child(div().flex_shrink_0().mt(px(5.)).size(px(8.)).rounded_full().bg(colour))
        .child(kit::body(review::headline(f).to_owned(), t.text).flex_1().min_w_0().whitespace_normal())
        .child(kit::small(kind, colour).flex_shrink_0())
        .child(kit::small(review::record_status(f), t.muted).flex_shrink_0())
        .child(kit::mono(review::where_(f), TYPE_SMALL, t.muted).flex_shrink_0());
    let answered = review::answer_words(f).map(|words| {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_1)
            .child(kit::small(strings::t("review.disposition"), t.muted).font_weight(FontWeight::SEMIBOLD))
            .child(kit::body(words, t.text).whitespace_normal())
    });
    div()
        .debug_selector(move || format!("review-finding-{round}-{n}"))
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .px(SPACE_3)
        .py(SPACE_2)
        .border_t_1()
        .border_color(t.line)
        .child(line)
        .children(answered.map(|a| div().pl(px(16.)).child(a)))
        .child(finding_body(f, t))
        .into_any_element()
}

fn record_note(round: usize, n: usize, note: &review::Note, t: &Theme) -> AnyElement {
    let line = div()
        .flex()
        .items_start()
        .gap(SPACE_2)
        .child(div().flex_shrink_0().mt(px(5.)).size(px(8.)).rounded_full().bg(t.muted))
        .child(kit::body(note.headline().to_owned(), t.text).flex_1().min_w_0().whitespace_normal())
        .child(kit::small(strings::t("review.record.note"), t.muted).flex_shrink_0())
        .child(kit::mono(note.where_(), TYPE_SMALL, t.muted).flex_shrink_0());
    div()
        .debug_selector(move || format!("review-note-{round}-{n}"))
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .px(SPACE_3)
        .py(SPACE_2)
        .border_t_1()
        .border_color(t.line)
        .child(line)
        .child(evidence_body(&note.detail, &note.spec_quote, &note.reproduction, t))
        .into_any_element()
}

// ---- the state sentence -----------------------------------------------------

struct Segment {
    text: String,
    colour: Hsla,
    strong: bool,
}

fn standing_segments(task: &Task, tl: &Timeline, activities: &[Activity], reason: Option<&str>, review: Option<&Review>, agent: Option<&AgentWait>, live: Option<&LiveRound>, checks: &[Value], t: &Theme) -> (Vec<Segment>, Hsla, &'static str) {
    let fact = |text: String| Segment { text, colour: t.muted, strong: false };
    let standing = |text: String, colour: Hsla| Segment { text, colour, strong: true };
    let said = |reason: Option<&str>| reason.map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned);
    let nothing = || strings::t("task.state.needed_nothing").to_owned();
    let decision = || {
        let continues = taskactions::continues_at(task.approval.as_ref().and_then(|a| a.waiting_for.as_deref()));
        strings::t(if continues { "task.state.needed_continue" } else { "task.state.needed_approve" }).to_owned()
    };
    let line = |first: Segment, evidence: Vec<String>, needed: String, glyph_colour: Hsla, glyph: &'static str| {
        let mut segments = vec![first];
        segments.extend(evidence.into_iter().map(fact));
        segments.push(fact(needed));
        (segments, glyph_colour, glyph)
    };
    let stopped = || standing(said(reason).map(|w| strings::tf("task.state.stopped", &[("reason", &w)])).unwrap_or_else(|| strings::t("task.state.stopped_word").to_owned()), t.bad);
    match task.outcome() {
        Outcome::Done => line(
            standing(strings::t("task.state.done").to_owned(), t.ok),
            vec![bot::signed_by(task)
                .map(|name| strings::tf("task.state.approved_by", &[("name", name)]))
                .unwrap_or_else(|| strings::t("task.state.approved_by_you").to_owned())],
            nothing(),
            t.ok,
            "✓",
        ),
        Outcome::Stopped => line(stopped(), Vec::new(), nothing(), t.bad, "!"),
        Outcome::Queued => {
            let slot = task.slot.as_ref();
            let mut evidence = Vec::new();
            if let Some(place) = slot.and_then(|s| s.place).filter(|p| *p > 0) {
                evidence.push(strings::tf("task.state.queued_place", &[("place", &strings::ordinal(place))]));
            }
            if let Some((running, max)) = slot.and_then(|s| Some((s.running?, s.max?))) {
                evidence.push(strings::tf("task.state.queued_holding", &[("running", &running.to_string()), ("max", &max.to_string())]));
            }
            if let Some(since) = slot.and_then(|s| s.since.as_deref()).filter(|s| !s.trim().is_empty()) {
                evidence.push(strings::tf("task.state.queued_since", &[("time", &strings::clock(since))]));
            }
            if let Some(fronted) = slot.and_then(|s| s.fronted.as_ref()) {
                evidence.push(strings::tf("task.state.queued_fronted", &[("name", &fronted.by), ("time", &fronted.at.as_deref().map(strings::clock).unwrap_or_default())]));
            }
            if evidence.is_empty() {
                evidence.extend(said(reason));
            }
            line(standing(strings::t("task.state.queued_word").to_owned(), t.muted), evidence, nothing(), t.muted, "◌")
        }
        Outcome::Working => {
            let evidence = task
                .resuming
                .as_ref()
                .map(|r| strings::tf("task.state.resuming_attempt", &[("attempt", &r.attempt.to_string()), ("limit", &r.limit.to_string())]))
                .unwrap_or_else(|| running_evidence(tl, activities, live, checks, review.is_some_and(Review::has_blocking)));
            line(Segment { text: strings::t("task.state.running").to_owned(), colour: if task.resuming.is_some() { t.warn } else { t.text }, strong: true }, vec![evidence], nothing(), t.warn, "…")
        }
        Outcome::WaitingForYou => {
            if let Some(w) = agent {
                return line(standing(strings::tf("task.state.agent", &[("summary", w.summary.trim())]), t.bad), Vec::new(), strings::t("task.state.needed_answer").to_owned(), t.violet, "?");
            }
            let waiting = |evidence: Vec<String>| line(standing(strings::t("task.state.waiting_for_you").to_owned(), t.violet), evidence, decision(), t.violet, "?");
            match review.map(Review::has_blocking) {
                Some(true) => waiting(vec![strings::t("task.state.review_blocking").to_owned()]),
                _ if taskactions::primary(task) == Some(TaskAction::Continue) && said(reason).is_some() => line(stopped(), Vec::new(), decision(), t.bad, "!"),
                _ => waiting(review.map(|_| vec![strings::t("task.state.review_none").to_owned()]).unwrap_or_default()),
            }
        }
    }
}

fn running_evidence(tl: &Timeline, activities: &[Activity], live: Option<&LiveRound>, checks: &[Value], blocking: bool) -> String {
    let tries = |step: Step, what: String| {
        let n = tl.standing(step, activities).attempts;
        if n > 1 { strings::tf("task.state.with_tries", &[("what", &what), ("n", &n.to_string())]) } else { what }
    };
    let checks_value = taskpane::ChecksValue::of(checks);
    let red = checks_value.as_ref().filter(|v| v.failed > 0).and_then(|v| v.first_failed.clone());
    let live_words = || match live {
        Some(l) => live::step_words(&l.step),
        None => strings::tf("task.state.round_running", &[("n", &tl.round().to_string())]),
    };
    let rework = || {
        let what = red.clone().unwrap_or_else(|| strings::t("task.state.reworking_finding").to_owned());
        strings::tf("task.state.reworking", &[("what", &what)])
    };
    match tl.running() {
        Some(step @ Step::Review) => {
            let since = tl.standing(step, activities).since;
            tries(step, since.map(|since| strings::tf("task.state.review_since", &[("time", &since)])).unwrap_or_else(|| strings::t("task.state.review_running").to_owned()))
        }
        Some(step @ Step::Checks) => {
            let going = checks_value
                .as_ref()
                .map(|v| strings::tf("task.state.checks_going", &[("running", &v.running.to_string()), ("total", &v.total.to_string())]))
                .unwrap_or_else(|| strings::t("task.state.the_checks").to_owned());
            tries(step, going)
        }
        _ if blocking || red.is_some() => tries(Step::Checks, rework()),
        Some(Step::Worked) => live_words(),
        Some(Step::Land) => strings::t("task.state.landing_running").to_owned(),
        Some(Step::History) => strings::t("task.state.history_running").to_owned(),
        _ => live_words(),
    }
}

fn state_line(segments: &[Segment], t: &Theme) -> Stateful<Div> {
    let mut row = div().id("task-state").debug_selector(|| "task-state".to_owned()).flex_1().flex().items_center().gap(SPACE_2).min_w_0();
    for (i, seg) in segments.iter().enumerate() {
        if i > 0 {
            row = row.child(kit::small("·", t.muted));
        }
        let mut line = kit::text(seg.text.clone(), TYPE_TITLE, seg.colour).min_w_0().whitespace_nowrap().overflow_hidden();
        if seg.strong {
            line = line.font_weight(FontWeight::SEMIBOLD);
        }
        if i > 0 {
            line = line.text_ellipsis();
        }
        let mut cell = div()
            .debug_selector({
                let probe = format!("task-state-{i}");
                move || probe.clone()
            })
            .min_w_0()
            .child(line);
        if i == 0 || i + 1 == segments.len() {
            cell = cell.flex_shrink_0();
        }
        row = row.child(cell);
    }
    row
}

fn metrics_line(app: &Shell, task: &Task, rows: &[Activity], cost: crate::cost::Cost, live: Option<&LiveRound>, t: &Theme) -> AnyElement {
    let id = |name: &str| format!("metric-{name}");
    let time = cost.parts.total.map(crate::cost::plain_secs).unwrap_or_else(|| strings::t("cost.dash").to_owned());
    let model = crate::cost::task_model_live(detail_model(app, &task.id).as_deref(), rows, live.and_then(|l| l.model.as_deref())).map(str::to_owned).unwrap_or_else(|| strings::t("cost.dash").to_owned());
    let tokens = crate::cost::tokens_total(&cost.model).map(strings::big).unwrap_or_else(|| strings::t("cost.dash").to_owned());
    kit::metric_line(t)
        .child(kit::metric(&id("time"), strings::t("cost.time"), time, true, t))
        .child(kit::metric(&id("model"), strings::t("cost.model"), model, false, t))
        .child(kit::metric(&id("tokens"), strings::t("cost.tokens_label"), tokens, false, t))
        .into_any_element()
}

fn merge_metrics_line(task: &Task, t: &Theme) -> AnyElement {
    let Some(cells) = taskpane::merge_metrics(task) else { return div().into_any_element() };
    let mut line = kit::metric_line(t);
    for (i, (key, label, value)) in cells.into_iter().enumerate() {
        line = line.child(kit::metric(&format!("metric-{key}"), label, value, i == 0, t));
    }
    line.into_any_element()
}

/// The model the task view names for a task, when its tab holds the view.
fn detail_model(app: &Shell, id: &str) -> Option<String> {
    app.state.task_tabs.get(id).and_then(|tt| tt.detail.as_ref()).and_then(|d| d.model.clone())
}

// ---- the actions ------------------------------------------------------------

/// The actions of this state, on one row: the ones that can be taken, and no others. Exactly
/// one is the doing action and it comes last, on the right (the mock's order): Continue where
/// a round stopped (its words say it starts the next round), Approve where a clean review
/// waits (it lands); the ones that ask a question or undo something sit to its left. While a
/// review is being reworked there is none, only cancel.
fn actions(id: &str, task: &Task, agent_waited: bool, deciding: bool, hand_over: bool, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let mut row = div().flex().items_center().gap(SPACE_2).flex_shrink_0();
    let weight = |a: &TaskAction| match a {
        TaskAction::Reject => 0,
        TaskAction::Front | TaskAction::Cancel => 1,
        TaskAction::Reopen => 2,
        TaskAction::Approve | TaskAction::Continue => 3,
    };
    let mut list = taskactions::actions(task);
    list.sort_by_key(weight);
    // What Continue says it does: the plain sentence, or the provider's limit and its reset
    // time when that is what stopped the round (the control plane's classification).
    let continue_hint = taskactions::continue_hint(task);
    for action in list {
        let id1 = id.to_owned();
        let hint: SharedString = continue_hint.clone().into();
        row = row.child(match action {
            // On its way: the words stay, the click does not.
            TaskAction::Continue if deciding => div().id("task-continue").debug_selector(|| "task-continue".to_owned()).child(kit::primary(strings::t("task.continue"), t).opacity(0.45)).into_any_element(),
            // When the agent stopped with questions, continuing is not plainly the way
            // forward either (the round goes on without an answer): the button keeps the
            // plain weight and the card says what to do.
            TaskAction::Continue if agent_waited => div().id("task-continue").debug_selector(|| "task-continue".to_owned()).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::Continue(id1.clone()), cx))).child(kit::secondary(strings::t("task.continue"), t)).into_any_element(),
            // A round that stopped (a stall, its budget, a failure): the next round runs
            // from the work it left. Nothing lands on this, and nothing can while the round
            // is unreviewed — the approve is not offered here.
            TaskAction::Continue => div()
                .id("task-continue")
                .debug_selector(|| "task-continue".to_owned())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::Continue(id1.clone()), cx)))
                .child(kit::primary(strings::t("task.continue"), t))
                .tooltip(move |_, cx| kit::tip(hint.clone(), cx))
                .into_any_element(),
            TaskAction::Approve if deciding => div().id("task-approve").debug_selector(|| "task-approve".to_owned()).child(kit::primary(strings::t("task.approve"), t).opacity(0.45)).into_any_element(),
            // When the agent stopped with questions and the run says nothing (an older
            // control plane, whose waits take an approve), approving is not the way forward:
            // the button keeps the plain weight and the card says what to do.
            TaskAction::Approve if agent_waited => div().id("task-approve").debug_selector(|| "task-approve".to_owned()).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::Approve(id1.clone()), cx))).child(kit::secondary(strings::t("task.approve"), t)).into_any_element(),
            TaskAction::Approve => div()
                .id("task-approve")
                .debug_selector(|| "task-approve".to_owned())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::Approve(id1.clone()), cx)))
                .child(kit::primary(strings::t("task.approve"), t))
                .tooltip(|_, cx| kit::tip(strings::t("task.approve_hint"), cx))
                .into_any_element(),
            // A danger action: the secondary weight with a red edge, and a confirmation step.
            TaskAction::Reject => div()
                .id("task-reject")
                .debug_selector(|| "task-reject".to_owned())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::OpenSheet(Sheet::Reject { task: id1.clone(), reason: String::new(), error: None }), cx)))
                .child(kit::danger(strings::t("task.reject"), t))
                .into_any_element(),
            TaskAction::Cancel => div()
                .id("task-cancel")
                .debug_selector(|| "task-cancel".to_owned())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::CancelTask(id1.clone()), cx)))
                .child(kit::secondary(strings::t("task.cancel"), t))
                .into_any_element(),
            TaskAction::Front => div()
                .id("task-front")
                .debug_selector(|| "task-front".to_owned())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::FrontTask(id1.clone()), cx)))
                .child(kit::secondary(strings::t("task.front"), t))
                .tooltip(|_, cx| kit::tip(strings::t("task.front_hint"), cx))
                .into_any_element(),
            TaskAction::Reopen => div()
                .id("task-reopen")
                .debug_selector(|| "task-reopen".to_owned())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ReopenTask(id1.clone()), cx)))
                .child(kit::secondary(strings::t("task.reopen"), t))
                .into_any_element(),
        });
    }
    // The task page's own menu: hand it to one of the project's bots, or take it back. It is
    // offered only when the control plane answered that it has the hand-over call.
    if hand_over {
        let id = id.to_owned();
        row = row.child(
            div()
                .id("task-more")
                .debug_selector(|| "task-more".to_owned())
                .flex()
                .items_center()
                .justify_center()
                .w(px(24.))
                .h(px(24.))
                .rounded_md()
                .text_color(t.muted)
                .cursor_pointer()
                .hover(|s| s.bg(t.panel))
                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    let project = this.state.task(&id).map(|t| t.project).unwrap_or_default();
                    this.dispatch(Msg::OpenMenu(TabMenu::Task { project, id: id.clone(), x: e.position().x.into(), y: e.position().y.into() }), cx)
                }))
                .child(kit::text("⋯", px(14.), t.muted)),
        );
    }
    row.into_any_element()
}

// ---- what needs you ---------------------------------------------------------

/// The card under the band: the questions the agent left, the reviewer's findings (the
/// current state first, notes folded in the header, the earlier rounds' findings folded under
/// them), or the checks that went red — whichever the state has.
fn needs_section(id: &str, review: Option<&Review>, agent: Option<&AgentWait>, checks: &[Value], tt: &TaskTab, t: &Theme, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let mut col = div().flex().flex_col().gap(SPACE_3);
    let mut any = false;
    if let Some(w) = agent {
        col = col.child(questions_card(w, t));
        any = true;
    }
    if let Some(r) = review.filter(|r| !r.findings.is_empty()) {
        col = col.child(findings_card(id, r, tt, t, cx));
        any = true;
    }
    if checks_failed(checks) {
        col = col.child(checks_card(checks, t));
        any = true;
    }
    any.then(|| col.into_any_element())
}

/// Whether any declared check ended red.
fn checks_failed(checks: &[Value]) -> bool {
    taskactions::latest_results(checks).iter().any(|v| taskpane::check_failed(taskpane::status(v)))
}

/// The reviewer's findings. The latest round's are the current state: the ones that block
/// now one per row, the rest (the notes) folded in the header. The earlier rounds' findings
/// are folded under them as history, never as blockers: a later review cleared each of them,
/// or it came back and its latest report is the one above.
fn findings_card(id: &str, r: &Review, tt: &TaskTab, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let (blocking, rest) = r.current_split();
    let earlier = r.earlier();
    let open = &tt.review_open;
    // The card's colour is its meaning: red while a finding blocks now, the grey of a note
    // when it holds only notes and history.
    let colour = if blocking.is_empty() { t.muted } else { t.bad };
    let mut head = div().flex().items_center().gap(SPACE_2);
    if !blocking.is_empty() {
        let count = strings::count("review.n_blocking", blocking.len() as u64, "blocking", "blocking");
        head = head.child(kit::body(count, t.bad).font_weight(FontWeight::SEMIBOLD));
    }
    if !rest.is_empty() {
        let notes = strings::count("review.n_notes", rest.len() as u64, "note", "notes");
        let id2 = id.to_owned();
        head = head.child(div().flex_1()).child(
            div()
                .id("task-notes")
                .debug_selector(|| "task-notes".to_owned())
                .flex()
                .items_center()
                .gap(SPACE_1)
                .px(SPACE_1)
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(t.panel))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleReviewNotes(id2.clone()), cx)))
                .child(kit::small(notes, t.muted).font_weight(FontWeight::SEMIBOLD))
                .child(kit::small(if tt.review_notes_open { "▾" } else { "▸" }, t.muted)),
        );
    }
    let mut card = kit::finding_card(colour, t).id("task-needs-findings").debug_selector(|| "task-needs-findings".to_owned());
    let current = blocking.len() + rest.len();
    if current > 0 {
        card = card.child(kit::card_header(colour, t).child(head));
    }
    for (i, f) in &blocking {
        card = card.child(finding_row(id, *i, f, open.contains(i), t, cx));
    }
    if tt.review_notes_open {
        for (i, f) in &rest {
            card = card.child(finding_row(id, *i, f, open.contains(i), t, cx));
        }
    }
    if !earlier.is_empty() {
        card = card.child(earlier_rounds_fold(id, &earlier, tt.review_history_open, open, current == 0, t, cx));
    }
    card.into_any_element()
}

/// The earlier rounds' findings, folded under the current ones: the header says how many
/// a later review resolved and how many came back; the click opens one quiet row per
/// finding, where each stands written on its row. `first` when nothing of the current state
/// is above it, so the fold is the card's own header.
fn earlier_rounds_fold(id: &str, earlier: &[(usize, &Finding)], history_open: bool, open: &BTreeSet<usize>, first: bool, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let id2 = id.to_owned();
    let words = review::earlier_parts(&earlier.iter().map(|(_, f)| *f).collect::<Vec<_>>());
    let mut head = div()
        .id("task-earlier-rounds")
        .debug_selector(|| "task-earlier-rounds".to_owned())
        .flex()
        .items_center()
        .gap(SPACE_2)
        .px(SPACE_3)
        .py(SPACE_2)
        .cursor_pointer()
        .hover(|s| s.bg(t.panel))
        .when(!first, |d| d.border_t_1().border_color(t.tint(t.muted, 0.20)))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleReviewHistory(id2.clone()), cx)))
        .child(kit::small(if history_open { "▾" } else { "▸" }, t.muted))
        .child(kit::small(words[0].clone(), t.muted).font_weight(FontWeight::SEMIBOLD));
    for part in &words[1..] {
        head = head.child(kit::small("·", t.muted)).child(kit::small(part.clone(), t.muted));
    }
    let mut col = div().flex().flex_col().child(head);
    if history_open {
        for (i, f) in earlier {
            col = col.child(finding_row(id, *i, f, open.contains(i), t, cx));
        }
    }
    col.into_any_element()
}

/// One finding: its mark, its headline and its file:line, opening to the detail, the spec
/// sentence it is held against and the reproduction. A finding of the current state that
/// blocks carries the bad colour; a note the muted one; a finding of an earlier round is
/// history, muted throughout, with where it stands said on its row.
fn finding_row(id: &str, i: usize, f: &Finding, open: bool, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let task = id.to_owned();
    let now = f.current();
    let colour = if !now || !f.blocking { t.muted } else { t.bad };
    let words = if now { t.text } else { t.muted };
    let status = (!now).then(|| review::status_line(f)).filter(|s| !s.is_empty());
    let mark = div().flex_shrink_0().mt(px(5.)).size(px(8.)).rounded_full().bg(colour);
    let line = div()
        .flex()
        .items_start()
        .gap(SPACE_2)
        .flex_1()
        .min_w_0()
        .child(mark)
        .child(kit::body(review::headline(f).to_owned(), words).flex_1().min_w_0().whitespace_normal())
        .children(status.map(|s| kit::small(s, t.muted).flex_shrink_0()))
        .child(kit::mono(review::where_(f), TYPE_SMALL, t.muted).flex_shrink_0())
        .child(kit::small(if open { "▾" } else { "▸" }, t.muted).flex_shrink_0());
    let selector = format!("finding-{id}-{i}");
    kit::finding_row(&format!("{id}-{i}"), colour, open, t)
        .debug_selector(move || selector.clone())
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleFinding(task.clone(), i), cx)))
        .child(line)
        .children(open.then(|| finding_body(f, t)))
        .into_any_element()
}

/// A finding's opened body: the detail, the spec quote, and the reproduction in monospace.
fn finding_body(f: &Finding, t: &Theme) -> Div {
    evidence_body(&f.detail, &f.spec_quote, &f.reproduction, t)
}

fn evidence_body(detail: &str, spec_quote: &str, reproduction: &str, t: &Theme) -> Div {
    let mut col = div().flex().flex_col().gap(SPACE_2).pl(px(16.)).pt(SPACE_1);
    for (label_id, text, mono) in [("review.detail", detail, false), ("review.spec_quote", spec_quote, false), ("review.reproduction", reproduction, true)] {
        if !text.trim().is_empty() {
            let body = if mono {
                kit::mono(text.to_owned(), TYPE_SMALL, t.text).p(SPACE_2).rounded_md().bg(t.panel).whitespace_normal()
            } else if label_id == "review.spec_quote" {
                kit::body(text.to_owned(), t.text).pl(SPACE_2).border_l_2().border_color(t.line).whitespace_normal()
            } else {
                kit::body(text.to_owned(), t.text).whitespace_normal()
            };
            col = col.child(div().flex().flex_col().gap(SPACE_1).child(kit::small(strings::t(label_id), t.muted).font_weight(FontWeight::SEMIBOLD)).child(body));
        }
    }
    col
}

/// The agent's questions: one per line, then the sentence that says how to answer them.
fn questions_card(w: &AgentWait, t: &Theme) -> AnyElement {
    let count = strings::count("review.n_notes", w.questions.len() as u64, "question", "questions");
    let mut card = kit::needs_card(t.warn, t)
        .id("task-questions")
        .debug_selector(|| "task-questions".to_owned())
        .child(
            kit::card_header(t.warn, t)
                .child(kit::body(strings::t("task.needs.answer_title"), t.warn).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(kit::small(count, t.muted)),
        );
    for q in &w.questions {
        card = card.child(
            div()
                .flex()
                .items_start()
                .gap(SPACE_2)
                .px(SPACE_3)
                .py(SPACE_1)
                .border_t_1()
                .border_color(t.tint(t.warn, 0.20))
                .child(div().flex_shrink_0().mt(px(5.)).size(px(8.)).rounded_full().bg(t.warn))
                .child(kit::body(q.clone(), t.text).min_w_0().whitespace_normal()),
        );
    }
    card.child(kit::small(strings::t("review.open_after"), t.muted).px(SPACE_3).py(SPACE_2).whitespace_normal()).into_any_element()
}

/// The checks that went red: every declared check on one row, its name, its repository and
/// how it ended; the reason under a red one.
fn checks_card(checks: &[Value], t: &Theme) -> AnyElement {
    let latest = taskactions::latest_results(checks);
    let count = strings::tf("task.checks_declared", &[("n", &latest.len().to_string())]);
    let mut card = kit::needs_card(t.bad, t)
        .id("task-needs-checks")
        .debug_selector(|| "task-needs-checks".to_owned())
        .child(
            kit::card_header(t.bad, t)
                .child(kit::body(strings::t("task.checks"), t.bad).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(kit::small(count, t.muted)),
        );
    for v in &latest {
        let id = v.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
        let repo = v.get("repo").and_then(Value::as_str).unwrap_or("").to_owned();
        let status = v.get("status").and_then(Value::as_str).unwrap_or("").to_owned();
        let (word, colour) = check_word(&status, t);
        let reason = v.get("error").or_else(|| v.get("reason")).and_then(Value::as_str).unwrap_or("").trim().to_owned();
        card = card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .px(SPACE_3)
                .py(SPACE_1)
                .border_t_1()
                .border_color(t.tint(t.bad, 0.20))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(SPACE_2)
                        .child(div().flex_shrink_0().mt(px(5.)).size(px(8.)).rounded_full().bg(colour))
                        .child(kit::mono(id, TYPE_SMALL, t.text).flex_shrink_0())
                        .children((!repo.is_empty()).then(|| kit::mono(repo, TYPE_SMALL, t.muted).flex_shrink_0()))
                        .child(div().flex_1())
                        .child(kit::small(word, colour).flex_shrink_0()),
                )
                .children((!reason.is_empty()).then(|| div().pl(px(16.)).child(kit::body(reason, t.bad).whitespace_normal()))),
        );
    }
    card.into_any_element()
}

fn check_word(status: &str, t: &Theme) -> (&'static str, Hsla) {
    match status {
        "green" | "passed" | "done" => (strings::t("step.done"), t.ok),
        "not-run" => (strings::t("step.not_run"), t.warn),
        s if s.is_empty() => (strings::t("step.running"), tone_colour(Tone::Running, t)),
        _ => (strings::t("step.stopped"), t.bad),
    }
}
// ---- the steps --------------------------------------------------------------

/// The colour of a step by how it stands (`crate::timeline::StepState`): green where a step
/// ended well (an approval too), red where it broke, amber where the run stopped for a
/// person, the accent where the run itself is, the text's own colour for what is neither
/// (a continue, a skipped landing), and the muted grey for a step this round has no row for
/// yet, so its line can say which round it waits for and be read. The timeline's own dot
/// for such a step is an outline in the line colour, as a pending stage always was.
pub fn tone_colour(tone: Tone, t: &Theme) -> Hsla {
    match tone {
        Tone::Ok => t.ok,
        Tone::Running => t.accent,
        Tone::Bad => t.bad,
        Tone::Warn => t.warn,
        Tone::Neutral => t.text,
        Tone::Waiting => t.muted,
    }
}

/// A stage's dot, painted from a canvas so a test can ask where the current one is: a
/// steady filled circle in the state's colour (nothing pulses), or an outline in the line
/// colour for a stage this round has no row for yet.
fn stage_dot(step: Step, state: StepState, current: bool, t: &Theme) -> impl IntoElement {
    let waiting = state.tone() == Tone::Waiting;
    let colour = if waiting { t.line } else { tone_colour(state.tone(), t) };
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if waiting {
                let mut quad = outline(bounds, colour, BorderStyle::default());
                quad.corner_radii = Corners::all(px(4.));
                window.paint_quad(quad);
            } else {
                let mut quad = fill(bounds, colour);
                quad.corner_radii = Corners::all(px(4.));
                window.paint_quad(quad);
            }
            record::mark_coloured(format!("timeline-dot-{}", step.id()), bounds, Some(colour));
            // Named for a test: the frame says the current stage's dot was drawn, and where.
            if current {
                record::mark("timeline-current", bounds);
            }
        },
    )
    .size(px(8.))
    .flex_shrink_0()
}

/// The small timeline on the fold's row: Worked → Checks → Review → Approval → Land →
/// History, one dot and one name per step, each step from its own rows (`crate::timeline`).
/// The current marker is on the step that runs now, or where the run stopped for a person.
fn timeline_view(tl: &Timeline, t: &Theme) -> Div {
    let current = tl.current();
    let mut row = div().flex().items_center().gap(px(2.));
    for (i, step) in Step::ALL.iter().enumerate() {
        if i > 0 {
            row = row.child(div().w(px(18.)).h(px(1.)).bg(t.line));
        }
        let state = tl.state(*step);
        let colour = if state.tone() == Tone::Waiting { t.muted } else { t.text };
        row = row.child(
            div().flex().items_center().gap(SPACE_1)
                .child(stage_dot(*step, state, current == Some(*step), t))
                .child(kit::small(strings::t(step.label()).to_owned(), colour)),
        );
    }
    row
}

/// The checks the task declared: one row per check, the failing ones first, each with the
/// repository, the word its latest result earns and the seconds its row took.
fn checks_pane(id: &str, checks: &[Value], tt: &TaskTab, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let rounds = taskactions::check_rounds(checks);
    let mut col = div()
        .id(TaskPane::Checks.pane_id())
        .debug_selector(|| TaskPane::Checks.pane_id().to_owned())
        .w_full()
        .flex()
        .flex_col()
        .gap(SPACE_1)
        .pl(kit::BAND_TEXT_LEFT)
        .pr(SPACE_4)
        .pt(SPACE_3)
        .pb(SPACE_4)
        .child(pane_marker(TaskPane::Checks));
    let Some((latest, earlier)) = rounds.split_last() else {
        return col.child(kit::body(strings::t("task.no_checks"), t.muted)).into_any_element();
    };
    if !earlier.is_empty() {
        col = col.child(kit::small(strings::count("n.rounds", rounds.len() as u64, "round", "rounds"), t.muted));
    }
    for v in ranked(&latest.rows) {
        let name = v.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
        let repo = v.get("repo").and_then(Value::as_str).unwrap_or("").to_owned();
        let seconds = check_elapsed(&tt.activities, &name, &repo).map(strings::duration);
        col = col.child(check_row(v, seconds, t).debug_selector(move || format!("task-check-{name}")));
    }
    if !earlier.is_empty() {
        col = col.child(earlier_checks_fold(id, earlier, tt.checks_earlier_open, t, cx));
    }
    col.into_any_element()
}

fn ranked<'a>(rows: &[&'a Value]) -> Vec<&'a Value> {
    let mut ranked: Vec<(u8, &Value)> = rows.iter().map(|v| (check_rank(taskpane::status(v)), *v)).collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, v)| v).collect()
}

fn check_row(v: &Value, seconds: Option<String>, t: &Theme) -> Div {
    let id = v.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
    let repo = v.get("repo").and_then(Value::as_str).unwrap_or("").to_owned();
    let (word, colour) = check_word(taskpane::status(v), t);
    let where_ran = (!taskpane::check_not_run(taskpane::status(v))).then(|| taskpane::where_ran(v)).flatten();
    div()
        .flex()
        .items_center()
        .gap(SPACE_2)
        .py(SPACE_1)
        .child(div().flex_shrink_0().size(px(8.)).rounded_full().bg(colour))
        .child(kit::mono(id, TYPE_SMALL, t.text).flex_shrink_0())
        .children((!repo.is_empty()).then(|| kit::mono(repo, TYPE_SMALL, t.muted).flex_shrink_0()))
        .children(where_ran.map(|w| kit::mono(w, TYPE_SMALL, t.muted).flex_shrink_0()))
        .child(div().flex_1())
        .child(kit::small(word, colour).flex_shrink_0())
        .children(seconds.map(|s| kit::mono(s, TYPE_SMALL, t.muted).flex_shrink_0()))
}

fn earlier_checks_fold(id: &str, earlier: &[taskactions::CheckRound<'_>], open: bool, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let task = id.to_owned();
    let words = taskactions::earlier_rounds_words(earlier.len());
    let head = div()
        .id("task-checks-earlier")
        .debug_selector(|| "task-checks-earlier".to_owned())
        .flex()
        .items_center()
        .gap(SPACE_2)
        .py(SPACE_1)
        .cursor_pointer()
        .hover(|s| s.bg(t.panel))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleChecksEarlier(task.clone()), cx)))
        .child(kit::small(if open { "▾" } else { "▸" }, t.muted))
        .child(kit::small(words, t.muted).font_weight(FontWeight::SEMIBOLD));
    let mut col = div().flex().flex_col().child(head);
    if open {
        for round in earlier.iter().rev() {
            let number = round.round.unwrap_or(1).to_string();
            let mut block = div()
                .flex()
                .flex_col()
                .gap(SPACE_1)
                .pl(SPACE_3)
                .pt(SPACE_1)
                .child(kit::small(strings::tf("task.checks_round", &[("n", &number)]), t.muted).font_weight(FontWeight::SEMIBOLD));
            for v in ranked(&round.rows) {
                let name = v.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
                let selector = format!("task-check-round-{number}-{name}");
                block = block.child(check_row(v, None, t).debug_selector(move || selector.clone()));
            }
            col = col.child(block);
        }
    }
    col.into_any_element()
}

/// Where a check's row goes: the failing ones first, then the ones still going, then the
/// ones that passed.
fn check_rank(status: &str) -> u8 {
    if taskpane::check_failed(status) {
        0
    } else if taskpane::check_running(status) || taskpane::check_not_run(status) {
        1
    } else {
        2
    }
}

/// The seconds a check's latest row took, matched by its id and, when the row names it, its
/// repository.
fn check_elapsed(activities: &[Activity], id: &str, repo: &str) -> Option<f64> {
    let kind = format!("verify:{id}");
    activities
        .iter()
        .rev()
        .filter(|a| a.kind == kind)
        .find(|a| a.result.as_ref().and_then(|r| r.get("repo")).and_then(Value::as_str).is_none_or(|r| repo.is_empty() || r == repo))
        .and_then(|a| a.elapsed_s)
}

/// The steps pane: the timeline, one line per step with its seconds, usage and latest row,
/// and the round's calls and the current step's time in the pane's header. What was the
/// folded Steps at the foot of the review screen: the fold is gone, the pane is the steps.
fn steps_pane(task: &Task, activities: &[Activity], usage: Option<&crate::usage::TaskUsage>, live: Option<&LiveRound>, review: Option<&Review>, t: &Theme) -> AnyElement {
    let tl = Timeline::of(activities, task);
    let now = now_ms();
    let rows = activity_rows(activities, live, &tl, task, now, t);
    let mut head = div()
        .id("task-steps")
        .debug_selector(|| "task-steps".to_owned())
        .flex()
        .items_center()
        .gap(SPACE_2)
        .child(kit::small(strings::t("task.steps"), t.muted).font_weight(FontWeight::SEMIBOLD))
        .child(div().flex_1());
    if let Some(l) = live {
        head = head
            .child(kit::small(live::round_calls(l), t.muted).whitespace_nowrap())
            .child(kit::small(live::step_elapsed_words(l, task.live_at_ms, now), t.muted).whitespace_nowrap());
    }
    // Whose task it is changed hands: each owner row is one line in the Steps, in the clock
    // of the person reading it ("nightwatch took this task, 19:31").
    let owner_changes: Vec<AnyElement> = activities
        .iter()
        .filter_map(bot::owner_change_line)
        .map(|line| div().debug_selector(|| "task-owner-change".to_owned()).child(kit::body(line, t.violet)).into_any_element())
        .collect();
    let records = review_records(review, activities, now, t);
    let mut col = div()
        .id(TaskPane::Steps.pane_id())
        .debug_selector(|| TaskPane::Steps.pane_id().to_owned())
        .w_full()
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .pl(kit::BAND_TEXT_LEFT)
        .pr(SPACE_4)
        .pt(SPACE_3)
        .pb(SPACE_4)
        .child(pane_marker(TaskPane::Steps))
        .child(head)
        .children((!owner_changes.is_empty()).then(|| div().flex().flex_col().gap(SPACE_1).children(owner_changes)))
        .child(timeline_view(&tl, t))
        .child(kit::group_header("task-activity", strings::t("task.activity"), None, None, t).debug_selector(|| "task-activity".to_owned()));
    if rows.is_empty() && records.is_none() {
        col = col.child(kit::body(strings::t("task.no_activity"), t.muted));
    }
    col = col.child(div().flex().flex_col().gap(SPACE_1).children(rows)).children(records);
    if let Some(usage) = usage.filter(|u| !u.is_empty()) {
        col = col
            .child(kit::group_header("task-usage", strings::t("usage.title"), None, None, t).debug_selector(|| "task-usage".to_owned()))
            .child(usage_rows(usage, t));
    }
    col.into_any_element()
}

/// One line per step: the dot, the name, the seconds it took, how it ended and what it used
/// (attempts merged, the numbers the rows carry). How it ended is the step's own latest row,
/// read by the timeline: the one step that runs says so in the accent, a step this round has
/// no row for yet waits in grey, the approval says its decision, and the row's reason takes
/// the state's colour. The running round's row carries nothing yet: its time and usage so
/// far come from the live view.
fn activity_rows(activities: &[Activity], live: Option<&LiveRound>, tl: &Timeline, task: &Task, now: i64, t: &Theme) -> Vec<AnyElement> {
    let mut by_step: Vec<(&str, Vec<&Activity>)> = Vec::new();
    for a in activities {
        match by_step.iter_mut().find(|(k, _)| *k == a.step()) {
            Some((_, v)) => v.push(a),
            None => by_step.push((a.step(), vec![a])),
        }
    }
    by_step
        .into_iter()
        .filter(|(_, rows)| row_says_something(rows, tl))
        .map(|(step, rows)| {
            let name = match step {
                "agent" => strings::t("step.agent"),
                "review" => strings::t("step.review"),
                "verify" => strings::t("step.verify"),
                "land" => strings::t("step.land"),
                "approval" => strings::t("step.approval"),
                "close" => strings::t("step.close"),
                "changed" => strings::t("step.changed"),
                _ => strings::t("step.other"),
            };
            let state = tl.state_of(&rows);
            let open = state.is_running();
            let said = matches!(state, StepState::Failed | StepState::Stopped(_) | StepState::Approval(_));
            let colour = tone_colour(state.tone(), t);
            let word = state.word(tl.round());
            let last = rows.last().copied();
            let step_of = last.and_then(Step::of_row);
            let standing = step_of.map(|s| tl.standing(s, activities));
            let driver = step_of.and_then(|s| tl.driver(s, activities));
            let mut elapsed: f64 = rows.iter().filter_map(|r| r.elapsed_s).sum();
            let (mut input, mut output, mut usage) = (0u64, 0u64, false);
            for r in &rows {
                if let Some(v) = r.tokens.as_ref() {
                    if let (Some(i), Some(o)) = (v.get("input").and_then(Value::as_u64), v.get("output").and_then(Value::as_u64)) {
                        input += i;
                        output += o;
                        usage = true;
                    }
                }
            }
            // The running round: its row is open and carries nothing yet.
            if let Some(l) = live.filter(|l| open && step == if l.kind == "review" { "review" } else { "agent" }) {
                elapsed += live::elapsed_s(l, task.live_at_ms, now);
                if l.tokens.input > 0 || l.tokens.output > 0 {
                    input += l.tokens.input;
                    output += l.tokens.output;
                    usage = true;
                }
            } else if open {
                elapsed += driver.and_then(|d| crate::timeline::open_elapsed_s(d, now)).unwrap_or(0.0);
            }
            let since = standing.as_ref().filter(|_| open).and_then(|s| s.since.clone());
            let resuming = (step == "agent" && open).then_some(task.resuming.as_ref()).flatten().map(|r| strings::tf("task.state.resuming_attempt", &[("attempt", &r.attempt.to_string()), ("limit", &r.limit.to_string())]));
            let usage = usage.then(|| strings::tf("cost.usage", &[("in", &strings::big(input)), ("out", &strings::big(output))]));
            let reason = match (said, rows.iter().rev().find_map(|r| crate::timeline::row_reason(r)), last.and_then(|r| r.reason.clone()).filter(|r| !r.trim().is_empty())) {
                (true, Some(r), _) => Some((r, colour)),
                (false, _, Some(r)) => Some((r, t.muted)),
                _ => None,
            };
            div()
                .debug_selector(move || format!("task-activity-{step}"))
                .flex()
                .items_center()
                .gap(SPACE_2)
                .child(div().flex_shrink_0().size(px(8.)).rounded_full().bg(colour))
                .child(kit::body(name, t.text))
                .child(kit::mono(strings::duration(elapsed), TYPE_SMALL, t.muted))
                .children(since.is_none().then(|| kit::small(word, colour)))
                .children(since.map(|s| kit::small(strings::tf("review.record.running_since", &[("time", &s)]), colour)))
                .children(resuming.map(|r| kit::small(r, colour)))
                .children(usage.map(|u| kit::mono(u, TYPE_SMALL, t.muted)))
                .children(reason.map(|(r, c)| kit::small(r, c).min_w_0().line_clamp(2)))
                .flex_wrap()
                .into_any_element()
        })
        .collect()
}

fn row_says_something(rows: &[&Activity], tl: &Timeline) -> bool {
    let state = tl.state_of(rows);
    if state.is_running() || matches!(state, StepState::Failed | StepState::Stopped(_) | StepState::Approval(_)) {
        return true;
    }
    let elapsed: f64 = rows.iter().filter_map(|r| r.elapsed_s).sum();
    let usage = rows.iter().any(|r| r.tokens.as_ref().is_some_and(|v| v.get("input").and_then(Value::as_u64).is_some_and(|i| i > 0) || v.get("output").and_then(Value::as_u64).is_some_and(|o| o > 0)));
    let reason = rows.iter().rev().find_map(|r| crate::timeline::row_reason(r)).is_some_and(|r| !r.trim().is_empty());
    elapsed.round() > 0.0 || usage || reason
}
