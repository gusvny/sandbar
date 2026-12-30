use gpui::*;

use crate::gateway::{self, Body, Cut, Machine, Table, TableKind};
use crate::state::*;
use crate::strings;
use crate::ui::app::Shell;
use crate::ui::parts::*;
use crate::ui::theme::Theme;

pub fn body(app: &mut Shell, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let now = now_ms();
    let content = gateway::section(&app.state, now);
    let cut = app.state.gateway.cut;
    let checking = app.state.health.checking;
    let show_details = app.state.health.show_details;
    let mut col = div().flex().flex_col();
    col = col.child(section(strings::t("settings.gateway.machine"), t)).child(machine(&content.machine, checking, show_details, t, cx));
    col = col.child(section(content.sources.heading.clone(), t)).child(report(&content.sources.body, t));
    col = col.child(section(content.usage.heading.clone(), t)).child(cuts(cut, t, cx)).child(report(&content.usage.body, t));
    col = col.child(section(content.latency.heading.clone(), t)).child(report(&content.latency.body, t));
    col.into_any_element()
}

fn machine(m: &Machine, checking: bool, show_details: bool, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let dot = if m.retry { t.bad } else if m.health == strings::t("settings.gateway.health_ok") { t.ok } else { t.muted };
    let mut col = div().flex().flex_col().gap_1();
    col = col.child(
        div().flex().items_center().gap_2()
            .child(div().flex_shrink_0().size(px(7.)).rounded_full().bg(dot))
            .child(mono(m.health.clone()).text_color(t.text))
            .children(m.sentence.clone().map(|s| label(s, px(12.5), t.text).min_w_0().whitespace_normal()))
            .child(div().flex_1())
            .child(label(m.version.clone(), px(11.5), t.muted).font_family("Menlo").flex_shrink_0()),
    );
    if m.retry {
        let details_label: SharedString = if show_details { strings::t("health.hide_details").into() } else { strings::t("health.details").into() };
        col = col.child(
            div().flex().items_center().gap_2().pl(px(15.))
                .child(div().id("gateway-retry").flex_shrink_0().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::HealthRetry, cx))).child(button(strings::t("health.try_again"), t).text_size(px(12.))).opacity(if checking { 0.5 } else { 1.0 }))
                .child(div().flex_shrink_0().id("gateway-details").cursor_pointer().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleHealthDetails, cx))).child(muted(details_label, t)).child(label("▾", px(10.), t.muted))),
        );
    }
    col = col.children(m.advice.clone().map(|line| label(line, px(12.), t.muted).whitespace_normal()));
    col = col.children(m.raw.clone().map(|raw| div().pl(px(15.)).child(mono(raw).text_color(t.muted).whitespace_normal())));
    col.into_any_element()
}

fn cuts(current: Cut, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let mut row = div().flex().flex_wrap().gap_1();
    for cut in Cut::ALL {
        let on = cut == current;
        row = row.child(
            div()
                .id(ElementId::Name(format!("gateway-cut-{}", cut.name()).into()))
                .debug_selector(move || format!("gateway-cut-{}", cut.name()))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if on { t.accent } else { t.line })
                .bg(if on { t.tint(t.accent, 0.12) } else { t.panel })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::GatewayCut(cut), cx)))
                .child(label(cut.word(), px(12.), if on { t.accent } else { t.text })),
        );
    }
    row.into_any_element()
}

fn report(body: &Body, t: &Theme) -> AnyElement {
    match body {
        Body::Reading => label(strings::t("settings.gateway.reading"), px(12.5), t.muted).into_any_element(),
        Body::Empty => label(strings::t("settings.gateway.empty"), px(12.5), t.muted).into_any_element(),
        Body::Failed(words) => label(words.clone(), px(12.5), t.bad).whitespace_normal().into_any_element(),
        Body::Table(table) => table_view(table, t),
    }
}

fn widths(table: &Table) -> Vec<f32> {
    match table.kind {
        TableKind::Sources => vec![0., 76., 150., 150.],
        TableKind::Usage => vec![0., 56., 76., 68., 68., 68., 84., 60., 68.],
        TableKind::Latency => vec![0., 52., 54., 54., 54., 54., 54., 54., 84., 88.],
    }
}

fn left_aligned(table: &Table) -> Vec<bool> {
    match table.kind {
        TableKind::Sources => vec![true, true, true, true],
        _ => vec![false; table.head.len()],
    }
}

fn table_view(table: &Table, t: &Theme) -> AnyElement {
    let widths = widths(table);
    let left = left_aligned(table);
    let mut col = div().flex().flex_col();
    if !table.groups.is_empty() {
        let mut at = 0;
        let groups = table.groups.iter().map(|g| {
            let width: f32 = widths[at..at + g.span].iter().sum();
            let l = left[at];
            at += g.span;
            cell(g.name.clone(), width, t.muted, false, l)
        });
        col = col.child(line(groups, t));
    }
    col = col.child(line(table.head.iter().zip(&widths).zip(&left).map(|((h, w), l)| cell(h.clone(), *w, t.muted, false, *l)), t));
    for cells in &table.rows {
        col = col.child(line(cells.iter().zip(&widths).zip(&left).map(|((c, w), l)| cell(c.clone(), *w, t.text, true, *l)), t));
    }
    col.into_any_element()
}

fn line(cells: impl Iterator<Item = Div>, t: &Theme) -> Div {
    div().flex().items_center().gap_2().py(px(2.)).border_b_1().border_color(t.line).children(cells)
}

fn cell(text: String, width: f32, colour: Hsla, code: bool, left: bool) -> Div {
    let mut box_ = if width > 0. { div().flex_shrink_0().w(px(width)) } else { div().flex_1().min_w_0() };
    if !left {
        box_ = box_.flex().justify_end();
    }
    let text: SharedString = text.into();
    let words = if code { mono(text.clone()).text_color(colour) } else { label(text.clone(), px(11.5), colour) };
    box_.min_w_0().whitespace_nowrap().overflow_hidden().child(words)
}
