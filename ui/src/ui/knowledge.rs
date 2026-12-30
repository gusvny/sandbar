use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::copy::Source;
use crate::knowledge::{self, Category, Mark};
use crate::model::KnowledgeEntry;
use crate::state::*;
use crate::strings;
use crate::ui::app::{ReaderDown, ReaderEnd, ReaderHome, ReaderPageDown, ReaderPageUp, ReaderUp, Shell};
use crate::ui::input::without_unwinding;
use crate::ui::parts::*;
use crate::ui::rail;
use crate::ui::theme::{Theme, fade};

// ---- the rail segment ---------------------------------------------------------

/// The search box at the top of the segment: one single-line field (every change goes to the
/// state at once; the list follows once the person pauses), and how many documents matched.
/// The field is filled from the state only when they differ (a reset).
pub fn search(app: &mut Shell, project: &str, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let field = app.knowledge_field.clone();
    let want = app.state.knowledge.draft.clone();
    if field.read(cx).text() != want {
        field.update(cx, |f, cx| f.set_text(&want, cx));
    }
    let weak = cx.weak_entity();
    field.update(cx, |f, _| {
        f.on_change = Some(std::rc::Rc::new(move |text, cx| {
            weak.update(cx, |this, cx| without_unwinding(|| this.knowledge_typed(text.to_owned(), cx))).ok();
        }));
    });
    let count = knowledge::searching(&app.state.knowledge.text)
        .then(|| strings::count("n.matches", knowledge::match_count(&app.state.knowledge_rows(project)) as u64, "match", "matches"));
    div().flex_shrink_0().px_1().pb_1().child(
        div().flex().items_center().gap_2()
            .child(div().id("know-search").debug_selector(|| "know-search".to_owned()).flex_1().min_w_0().px_2().py_1().rounded_lg().border_1().border_color(t.line).bg(t.bg).child(field))
            .children(count.map(|c| label(c, px(11.), t.muted).flex_shrink_0())),
    ).into_any_element()
}

/// The rows of the segment, as direct children of the scroll container; the selected
/// row's place is kept for the keys.
pub fn list(app: &mut Shell, project: &str, t: &Theme, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let rows = app.state.knowledge_rows(project);
    let selected = app.state.knowledge.selected.clone();
    let error = app.state.knowledge.errors.get(project).cloned();
    let loaded = app.state.knowledge.entries.contains_key(project);
    let has_any = app.state.knowledge.entries.get(project).is_some_and(|e| !e.is_empty());
    let searching = knowledge::searching(&app.state.knowledge.text);
    app.rail_selected_index = None;
    if let Some(e) = error {
        let old = e.contains("404");
        return vec![div().px_1().py_2().flex().flex_col().gap_1()
            .child(label(strings::t(if old { "know.too_old" } else { "know.unreadable" }), px(12.5), t.muted).whitespace_normal())
            .children((!old).then(|| mono(e).text_color(t.muted).whitespace_normal().text_size(px(11.))))
            .into_any_element()];
    }
    if loaded && !has_any {
        return vec![label(strings::t("know.none"), px(13.), t.muted).px_1().py_2().into_any_element()];
    }
    if !loaded {
        return vec![label(strings::t("rail.loading"), px(13.), t.muted).px_1().py_2().into_any_element()];
    }
    if rows.is_empty() {
        return vec![label(strings::t("know.nothing_in_filter"), px(13.), t.muted).px_1().py_2().into_any_element()];
    }
    let mut index = 0usize;
    let mut selected_index = None;
    let mut col: Vec<AnyElement> = Vec::new();
    for r in &rows {
        let on = selected.as_deref() == Some(r.id.as_str());
        if on {
            selected_index = Some(index);
        }
        index += 1;
        col.push(if r.dir { folder_row(r, t, cx).into_any_element() } else { row(project, r, on, searching, t, cx).into_any_element() });
    }
    app.rail_selected_index = selected_index;
    col.push(div().mt_2().px_1().child(label(strings::t("know.keys.tree"), px(11.), fade(t.muted, 0.8))).into_any_element());
    col
}

fn folder_row(r: &knowledge::Row, t: &Theme, cx: &mut Context<Shell>) -> Stateful<Div> {
    let repo = r.repo.clone();
    let path = r.path.clone();
    let probe = format!("kdir-{}", r.id);
    let chevron: &'static str = if r.open { "▾" } else { "▸" };
    div()
        .id(ElementId::Name(format!("kdir-{}", r.id).into()))
        .debug_selector(move || probe)
        .w_full()
        .flex()
        .items_center()
        .gap_1()
        .mt(px(2.))
        .pl(px(8. + 14. * r.depth as f32))
        .pr_2()
        .py(px(3.))
        .rounded_md()
        .when(r.expandable, |d| {
            d.cursor_pointer().hover(|s| s.bg(t.panel)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::KnowledgeToggleDir(repo.clone(), path.clone()), cx)))
        })
        .child(label(chevron, px(9.), t.muted).when(!r.expandable, |d| d.opacity(0.)))
        .child(label(r.name.clone(), px(12.5), t.text).font_weight(FontWeight::MEDIUM).min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis())
}

/// The status mark of a row: filled, hollow or a strike (the title is struck too).
fn mark_of(m: Mark, t: &Theme) -> AnyElement {
    match m {
        Mark::Filled => div().flex_shrink_0().mt(px(6.)).size(px(7.)).rounded_full().bg(t.muted).into_any_element(),
        Mark::Hollow => div().flex_shrink_0().mt(px(6.)).size(px(7.)).rounded_full().border_1().border_color(t.muted).into_any_element(),
        Mark::Struck => div().flex_shrink_0().mt(px(9.)).w(px(7.)).h(px(1.)).bg(t.muted).into_any_element(),
    }
}

fn status_word(e: &KnowledgeEntry) -> String {
    let known = match e.status.as_str() {
        "final" => Some("know.status.final"),
        "draft" => Some("know.status.draft"),
        "discussion" => Some("know.status.discussion"),
        "retired" => Some("know.status.retired"),
        "completed" => Some("know.status.completed"),
        "canceled" | "cancelled" => Some("know.status.canceled"),
        _ => None,
    };
    known.map(strings::t).unwrap_or(&e.status).to_owned()
}

/// A date as the row shows it: the server's day (`2026-12-01`) as it is, an RFC 3339
/// time as the day.
fn day_of(s: &str) -> String {
    if s.len() == 10 && s.chars().filter(|c| *c == '-').count() == 2 {
        return s.to_owned();
    }
    strings::day(s)
}

fn row(project: &str, r: &knowledge::Row, selected: bool, searching: bool, t: &Theme, cx: &mut Context<Shell>) -> Stateful<Div> {
    let p = project.to_owned();
    let id = r.id.clone();
    let repo = r.repo.clone();
    let path = r.path.clone();
    let title = r.entry.as_ref().map(knowledge::row_title).unwrap_or(&r.name).to_owned();
    let mark = r.entry.as_ref().map(|e| knowledge::mark(Category::parse(&e.category), &e.status));
    let struck = mark == Some(Mark::Struck);
    let history = r.entry.as_ref().is_some_and(|e| e.category == "history");
    let task = r.entry.as_ref().and_then(|e| e.task.clone()).unwrap_or_default();
    let date = r.entry.as_ref().map(|e| day_of(&e.updated)).unwrap_or_default();
    let status = r.entry.as_ref().map(status_word).unwrap_or_default();
    let category = r.entry.as_ref().map(|e| strings::t(Category::parse(&e.category).heading())).unwrap_or_default();
    let probe = format!("know-{id}");
    let shown = title.clone();
    let shown_path = path.clone();
    div()
        .id(ElementId::Name(format!("know-{id}").into()))
        .debug_selector(move || probe)
        .w_full()
        .mt(px(2.))
        .flex()
        .items_start()
        .gap_2()
        .rounded_md()
        .border_l_2()
        .border_color(if selected { t.accent } else { gpui::transparent_black() })
        .pl(px(8. + 14. * r.depth as f32))
        .pr_2()
        .py(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(t.panel))
        .bg(if selected { t.panel } else { gpui::transparent_black() })
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.dispatch(Msg::KnowledgeSelect(Some(id.clone())), cx);
            this.dispatch(Msg::OpenTab(p.clone(), CentreTab::Knowledge { repo: repo.clone(), path: path.clone(), title: title.clone() }), cx);
            window.focus(&this.reader_focus);
        }))
        .children(mark.map(|m| mark_of(m, t)))
        .child(
            div().flex_1().min_w_0().flex().flex_col().gap(px(3.))
                .child(label(shown, px(13.), if struck { t.muted } else { t.text }).min_w_0().whitespace_normal().line_clamp(2).when(struck, |d| d.line_through()))
                .children(r.entry.as_ref().map(|_| {
                    div().flex().items_center().gap_2().flex_wrap()
                        .children(history.then(|| mono(task).text_size(px(11.)).text_color(t.muted)))
                        .child(label(category, px(11.), t.muted))
                        .child(label(status, px(11.), t.muted))
                        .child(label(date, px(11.), t.muted))
                }))
                .children(searching.then(|| mono(shown_path).text_size(px(10.5)).text_color(fade(t.muted, 0.8)).min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis())),
        )
}

// ---- the reader tab -----------------------------------------------------------

/// The centre tab with a knowledge entry: the metadata header (title, category, status,
/// updated, tags; for history the task, a click opens it) and the body as Markdown.
pub fn render_tab(app: &mut Shell, project: &str, repo: &str, path: &str, title: &str, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = app.theme;
    let key = CentreTab::Knowledge { repo: repo.to_owned(), path: path.to_owned(), title: title.to_owned() }.key();
    let _ = &t;
    let entry = app.state.knowledge_entry(project, &format!("{repo}:{path}"));
    let tab = app.state.knowledge.tabs.get(&key).cloned().unwrap_or_default();
    let scroll = app.reader_scroll.clone();
    let focus = app.reader_focus.clone();
    let body: AnyElement = match (&tab.content, tab.loading) {
        (_, true) => div().id("know-loading").p_5().child(label(strings::t("know.body_loading"), px(13.), t.muted)).into_any_element(),
        // `items_start`: in a flex row a child stretches to the row's height, so the document's
        // column measured as tall as the viewport and the reader could not scroll. Its own
        // content height is what makes the scroll range real.
        (Ok(text), false) => div()
            .id("know-body")
            .debug_selector(|| "know-body".to_owned())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .track_focus(&focus)
            .key_context("Reader")
            .on_action(cx.listener(|this, _: &ReaderUp, _, cx| this.reader_key(crate::scroll::ReaderKey::LineUp, cx)))
            .on_action(cx.listener(|this, _: &ReaderDown, _, cx| this.reader_key(crate::scroll::ReaderKey::LineDown, cx)))
            .on_action(cx.listener(|this, _: &ReaderPageUp, _, cx| this.reader_key(crate::scroll::ReaderKey::PageUp, cx)))
            .on_action(cx.listener(|this, _: &ReaderPageDown, _, cx| this.reader_key(crate::scroll::ReaderKey::PageDown, cx)))
            .on_action(cx.listener(|this, _: &ReaderHome, _, cx| this.reader_key(crate::scroll::ReaderKey::Top, cx)))
            .on_action(cx.listener(|this, _: &ReaderEnd, _, cx| this.reader_key(crate::scroll::ReaderKey::End, cx)))
            .px(px(20.))
            .py_3()
            .flex()
            .items_start()
            .justify_center()
            .child(div().w(px(760.)).max_w_full().min_w_0().flex().flex_col().gap(px(8.)).children(crate::ui::markdown::render(&crate::markdown::parse(knowledge::body(text)), 14., t.text, None, &t, app, window, cx, &key.replace([':', '/', '.'], "-"))))
            .into_any_element(),
        (Err(e), false) => div().id("know-notice").p_5().flex().flex_col().gap_2().child(label(strings::t("know.body_unreadable"), px(13.), t.muted)).child(mono(e.clone()).text_color(t.muted).whitespace_normal()).into_any_element(),
    };
    let meta: AnyElement = match entry.as_ref() {
        Some(e) => header(e, &t, cx),
        None => div().flex_1().min_w_0().child(label(title.to_owned(), px(15.), t.text).font_weight(FontWeight::SEMIBOLD).min_w_0().whitespace_normal()).into_any_element(),
    };
    let ok = matches!(tab.content, Ok(ref x) if !x.is_empty()) && !tab.loading;
    let key2 = key.clone();
    div().size_full().flex().flex_col().min_h_0()
        .child(
            div().flex().items_start().gap_3().px(px(20.)).py_2().border_b_1().border_color(t.line).flex_shrink_0()
                .child(meta)
                .child(div().ml_auto().flex_shrink_0().flex().items_center().gap_2()
                    // Show again is always there: the document may have changed on disk.
                    .child(div().id("know-reload").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::KnowledgeReload(key2.clone()), cx))).child(button(strings::t("know.show_again"), &t).text_size(px(12.))))
                    .children(ok.then(|| {
                        div().id("know-copy").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.write_clipboard(Some(Source::KnowledgeBody), cx))).child(button(rail::flash_word(app, Source::KnowledgeBody), &t).text_size(px(12.)))
                    }))),
        )
        .child(body)
        .into_any_element()
}

/// The metadata header of an entry.
fn header(e: &KnowledgeEntry, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let history = e.category == "history";
    let task = e.task.clone().unwrap_or_default();
    let has_task = !task.is_empty();
    let struck = knowledge::mark(Category::parse(&e.category), &e.status) == Mark::Struck;
    div().flex_1().min_w_0().flex().flex_col().gap(px(4.))
        .child(
            div().flex().items_center().gap_2().flex_wrap()
                .child(label(knowledge::row_title(e).to_owned(), px(15.), if struck { t.muted } else { t.text }).font_weight(FontWeight::SEMIBOLD).min_w_0().whitespace_normal())
                .child(label(strings::t(Category::parse(&e.category).heading()), px(11.5), t.accent).px_2().py(px(2.)).rounded_full().bg(t.tint(t.accent, 0.12)))
                .child(label(status_word(e), px(11.5), t.muted))
                .child(label(strings::tf("know.updated", &[("date", &day_of(&e.updated))]), px(11.5), t.muted)),
        )
        .child(
            div().flex().items_center().gap_2().flex_wrap()
                .children(e.tags.iter().map(|tag| mono(tag.clone()).text_size(px(11.)).text_color(t.muted).px_1().rounded_md().bg(t.tint(t.muted, 0.1))))
                .children(history.then(|| {
                    let task2 = task.clone();
                    div().id(ElementId::Name(format!("know-task-{}", e.path).into())).flex().items_center().cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !task.is_empty() {
                            this.dispatch(Msg::OpenTab(this.selected_id(), CentreTab::Task(task.clone())), cx);
                        }
                    })).child(mono(strings::tf("know.task", &[("id", &task2)])).text_color(if has_task { t.accent } else { t.muted })).tooltip(|_, cx| tip(strings::t("know.open_task"), cx))
                })),
        )
        .into_any_element()
}
