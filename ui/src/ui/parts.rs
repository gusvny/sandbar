//! Small view parts shared by every pane: buttons, chips, labels. No words live here.

use gpui::*;
use crate::model::Outcome;
use crate::state::Health;
use crate::ui::record;
use crate::ui::theme::Theme;

pub fn mono(s: impl Into<SharedString>) -> Div {
    let s: SharedString = s.into();
    div().font_family("Menlo").text_size(px(12.)).child(record::wrap(s.clone(), s))
}

pub fn label(s: impl Into<SharedString>, size: Pixels, color: Hsla) -> Div {
    let s: SharedString = s.into();
    div().text_size(size).text_color(color).child(record::wrap_coloured(s.clone(), color, s))
}

pub fn muted(s: impl Into<SharedString>, t: &Theme) -> Div {
    label(s, px(12.), t.muted)
}

pub fn button(s: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let s: SharedString = s.into();
    div()
        .id(ElementId::Name(format!("btn-{:?}", s.as_ref()).into()))
        .flex()
        .items_center()
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(t.line)
        .bg(t.panel)
        .text_size(px(13.))
        .text_color(t.text)
        .cursor_pointer()
        .child(record::wrap(s.clone(), s))
}

pub fn primary(s: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let s: SharedString = s.into();
    div()
        .id(ElementId::Name(format!("pbtn-{:?}", s.as_ref()).into()))
        .flex()
        .items_center()
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(t.accent)
        .bg(t.accent)
        .text_size(px(13.))
        .text_color(white())
        .cursor_pointer()
        .child(record::wrap(s.clone(), s))
}

/// The outcome a task is in, as a tinted chip.
pub fn chip(outcome: Outcome, text: impl Into<SharedString>, t: &Theme) -> Div {
    let s: SharedString = text.into();
    let c = match outcome {
        Outcome::Done => t.ok,
        Outcome::WaitingForYou => t.violet,
        Outcome::Queued => t.muted,
        Outcome::Working => t.warn,
        Outcome::Stopped => t.bad,
    };
    div()
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_full()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c)
        .bg(t.tint(c, 0.13))
        .child(record::wrap(s.clone(), s))
}

/// A section heading in the rail: small, muted, upper case.
pub fn section(s: impl Into<SharedString>, t: &Theme) -> Div {
    let s: SharedString = s.into();
    div().mt_3().mb_2().px_1().text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child(record::wrap(s.clone(), s))
}

/// The dot while something runs or waits: one steady colour, no frame ever changes it.
pub fn run_dot(colour: Hsla) -> Div {
    div().flex_shrink_0().size(px(6.)).rounded_full().bg(colour)
}

pub fn needs_badge(n: usize, t: &Theme) -> Option<Div> {
    if n == 0 {
        return None;
    }
    Some(
        div()
            .flex_shrink_0()
            .min_w(px(18.))
            .h(px(18.))
            .px_1()
            .rounded_full()
            .bg(t.tint(t.violet, 0.16))
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.violet)
            .flex()
            .items_center()
            .justify_center()
            .child(record::wrap(SharedString::from(n.to_string()), SharedString::from(n.to_string()))),
    )
}

pub fn tag(s: impl Into<SharedString>, colour: Hsla, t: &Theme) -> Div {
    div().flex_shrink_0().px_2().py(px(3.)).rounded_md().border_1().border_color(colour).bg(t.tint(colour, 0.16)).font_weight(FontWeight::SEMIBOLD).child(label(s, px(11.5), colour))
}

pub fn health_line(health: &Health, _t: &Theme) -> Option<SharedString> {
    match health {
        Health::Unknown | Health::Ok => None,
        Health::Unreachable(_) => Some(crate::strings::t("health.unreachable").into()),
        Health::Degraded(_) => Some(crate::strings::t("health.degraded").into()),
    }
}

/// A one-line tooltip. It tells the live pages when it shows and, when GPUI drops it, that it
/// is gone: a tooltip is GPUI content, which a native page in the chat would cover, so the
/// pages are taken out while one is up (`ui::live::TipSink`). Made by `tip`.
pub struct Tip {
    lines: Vec<SharedString>,
    /// The window's channel, when it has one: the view's last word goes through it.
    live: Option<futures::channel::mpsc::UnboundedSender<crate::state::Msg>>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_2().py_1().rounded_md().bg(rgb(0x333333)).text_size(px(12.)).text_color(white()).flex().flex_col().gap(px(2.)).children(self.lines.iter().map(|line| div().child(record::wrap(line.clone(), line.clone()))))
    }
}

impl Drop for Tip {
    /// GPUI drops the view when the tooltip goes away: the pages may come back.
    fn drop(&mut self) {
        crate::ui::live::tooltip_gone(&self.live);
    }
}

/// The tooltip view for `text`, as the `.tooltip(...)` builders take it. GPUI calls the builder
/// when it shows the tooltip, so the page hides from here on.
pub fn tip(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
    let text: SharedString = text.into();
    let lines: Vec<SharedString> = text.split('\n').map(|line| SharedString::from(line.to_owned())).collect();
    let live = crate::ui::live::tooltip_shown(cx);
    cx.new(|_| Tip { lines, live }).into()
}
