//! The component set the front-end's new screens are built from, and the only one: the type
//! scale (12, 13, 15 px with fixed line heights), the spacing scale (4, 8, 12, 20 px), the
//! list row, the group header, the panel, the primary and secondary button, and the danger
//! style. A screen built after the front-end rebuild uses this set and nothing else. The
//! screens that were there before it are not touched by this ticket and still use `parts`.
//!
//! One place for the numbers, so every new screen agrees on them: a label is one of three
//! sizes and keeps the line height that goes with it, a gap is one of four, and a button is
//! either the one action of a screen (primary), the quiet one (secondary) or a danger (the
//! secondary weight in the bad colour, always followed by one confirmation step).

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::botlook::{Look, Mark};
use crate::ui::record;
use crate::ui::theme::Theme;

// ---- the scale --------------------------------------------------------------

/// 12 px type: meta lines, chips, field labels. Line height 16.
pub const TYPE_SMALL: Pixels = px(12.);
/// 13 px type: everything a person reads in a sentence. Line height 18.
pub const TYPE_BODY: Pixels = px(13.);
/// 15 px type: the one line a screen is about. Line height 20.
pub const TYPE_TITLE: Pixels = px(15.);

/// The fixed line heights, one per type size.
pub const LINE_SMALL: Pixels = px(16.);
pub const LINE_BODY: Pixels = px(18.);
pub const LINE_TITLE: Pixels = px(20.);

/// The four gaps.
pub const SPACE_1: Pixels = px(4.);
pub const SPACE_2: Pixels = px(8.);
pub const SPACE_3: Pixels = px(12.);
pub const SPACE_4: Pixels = px(20.);

/// The line height that belongs to a type size: fixed, never the font's own.
pub fn line_of(size: Pixels) -> Pixels {
    if size <= TYPE_SMALL {
        LINE_SMALL
    } else if size <= TYPE_BODY {
        LINE_BODY
    } else {
        LINE_TITLE
    }
}

// ---- text -------------------------------------------------------------------

/// A run of text at one of the three sizes, with that size's fixed line height. The text is
/// reported to a recording test frame (`record`) with its colour, so a test reads what a
/// person sees, and in which colour.
pub fn text(s: impl Into<SharedString>, size: Pixels, color: Hsla) -> Div {
    let s: SharedString = s.into();
    div().text_size(size).line_height(line_of(size)).text_color(color).child(record::wrap_coloured(s.clone(), color, s))
}

/// The small line: meta, counts, hints.
pub fn small(s: impl Into<SharedString>, color: Hsla) -> Div {
    text(s, TYPE_SMALL, color)
}

/// The body line: a sentence.
pub fn body(s: impl Into<SharedString>, color: Hsla) -> Div {
    text(s, TYPE_BODY, color)
}

/// The title line: the one thing a screen is about.
pub fn title(s: impl Into<SharedString>, color: Hsla) -> Div {
    text(s, TYPE_TITLE, color)
}

/// A number or a path, in the monospace face at one of the three sizes (reported with its
/// colour, like `text`).
pub fn mono(s: impl Into<SharedString>, size: Pixels, color: Hsla) -> Div {
    let s: SharedString = s.into();
    div().font_family("Menlo").text_size(size).line_height(line_of(size)).text_color(color).child(record::wrap_coloured(s.clone(), color, s))
}

// ---- surfaces ---------------------------------------------------------------

/// A panel: a bordered surface that holds one thing (the changed files, the diff).
pub fn panel(t: &Theme) -> Div {
    div().rounded_md().border_1().border_color(t.line).overflow_hidden().bg(t.bg)
}

/// A group header: what the group is, how many are in it, and — when it can fold — which
/// way it is folded. The caller gives the click; the kit only draws it.
pub fn group_header(id: &str, label: impl Into<SharedString>, count: Option<SharedString>, folded: Option<bool>, t: &Theme) -> Stateful<Div> {
    let label: SharedString = label.into();
    div()
        .id(ElementId::Name(format!("group-{id}").into()))
        .flex()
        .items_center()
        .gap(SPACE_1)
        .px(SPACE_1)
        .py(px(2.))
        .rounded_md()
        .hover(|s| s.bg(t.panel))
        .children(folded.map(|f| text(if f { "▸" } else { "▾" }, TYPE_SMALL, t.muted)))
        .child(text(label, TYPE_SMALL, t.muted).font_weight(FontWeight::SEMIBOLD))
        .children(count.map(|c| text(c, TYPE_SMALL, t.muted)))
}

/// A list row: one thing per line, the selected one tinted, the pointer over it a shade.
pub fn list_row(id: &str, selected: bool, t: &Theme) -> Stateful<Div> {
    div()
        .id(ElementId::Name(format!("row-{id}").into()))
        .flex()
        .items_start()
        .gap(SPACE_2)
        .px(SPACE_2)
        .py(SPACE_1)
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(t.panel))
        .when(selected, |d| d.bg(t.tint(t.accent, 0.12)))
}

// ---- the verdict band -------------------------------------------------------

/// Where every line of a task screen starts: the band's 20 px padding, the 28 px status
/// glyph and the 12 px gap after it. The title, the sentence, the figures, the needs-you
/// card and the tab bar's first tab all share this left edge; no child adds one of its own.
pub const BAND_TEXT_LEFT: Pixels = px(60.);

pub const BAND_ATTENTION_HEIGHT: Pixels = px(92.);
pub const BAND_QUIET_HEIGHT: Pixels = px(68.);

const BAND_ATTENTION_TOP: Pixels = px(4.);
const BAND_QUIET_TOP: Pixels = px(4.);

pub fn band_metrics(attention: bool) -> (Pixels, Pixels) {
    if attention {
        (BAND_ATTENTION_HEIGHT, BAND_ATTENTION_TOP)
    } else {
        (BAND_QUIET_HEIGHT, BAND_QUIET_TOP)
    }
}

pub fn verdict_band(attention: bool, t: &Theme) -> Div {
    let (height, _) = band_metrics(attention);
    div().flex_shrink_0().w_full().min_h(height).flex().items_start().gap(SPACE_3).px(SPACE_4).border_b_1().border_color(t.line)
}

/// The round glyph at the band's left: 28 px, the state's colour, one mark inside.
pub fn status_glyph(colour: Hsla, glyph: impl Into<SharedString>) -> Div {
    div().flex_shrink_0().size(px(28.)).rounded_full().bg(colour).flex().items_center().justify_center().child(text(glyph, TYPE_BODY, white()).font_weight(FontWeight::BOLD))
}

/// The metric line: the figures on one row under the state sentence, each a small label
/// and a small number in the monospace face, with a 1 px rule between neighbours. Its cells
/// are centred on the row, not on a baseline, so the rules share one height.
pub fn metric_line(t: &Theme) -> Div {
    let _ = t;
    div().flex().items_center().w_full().min_w_0()
}

/// One figure of the metric line: `id` names it for a test, `first` drops its left rule.
pub fn metric(id: &str, label: impl Into<SharedString>, value: impl Into<SharedString>, first: bool, t: &Theme) -> Stateful<Div> {
    let id = id.to_owned();
    let mut cell = div().flex().items_center().gap(SPACE_1).min_w_0().flex_shrink_0();
    if !first {
        let rule_id = format!("{id}-rule");
        cell = cell.child(
            div()
                .id(ElementId::Name(rule_id.clone().into()))
                .debug_selector(move || rule_id.clone())
                .flex_shrink_0()
                .w(px(1.))
                .h(px(12.))
                .mx(SPACE_3)
                .bg(t.line),
        );
    }
    cell.id(ElementId::Name(id.clone().into()))
        .debug_selector(move || id.clone())
        .child(small(label, t.muted).flex_shrink_0())
        .child(mono(value, TYPE_SMALL, t.text).font_weight(FontWeight::SEMIBOLD).min_w_0().whitespace_nowrap().overflow_hidden())
}

// ---- the tab bar ------------------------------------------------------------

/// The bar under a task's needs-you card: 36 px, a hairline below, the tabs side by side.
/// It starts at the band's text edge and does not scroll with the pane under it.
pub fn tab_bar(t: &Theme) -> Stateful<Div> {
    div()
        .id("task-tabbar")
        .debug_selector(|| "task-tabbar".to_owned())
        .flex_shrink_0()
        .w_full()
        .h(px(36.))
        .flex()
        .items_center()
        .gap(SPACE_1)
        .pl(BAND_TEXT_LEFT)
        .pr(SPACE_4)
        .border_b_1()
        .border_color(t.line)
}

/// One part of a tab's value: the text and the colour it is drawn in (the words muted, the
/// added lines green, the removed ones red).
#[derive(Debug, Clone, PartialEq)]
pub struct TabValue {
    pub text: SharedString,
    pub colour: Hsla,
}

/// A tab: its label at 13/18 and, when it has one, its value at 12/16 mono; the active one
/// is the text colour with a 2 px underline in the accent, the others muted. No pill, no
/// badge: the pointer over it is a tint of the panel and nothing else.
pub fn tab(id: &str, label: impl Into<SharedString>, values: Vec<TabValue>, active: bool, t: &Theme) -> Stateful<Div> {
    let id = id.to_owned();
    let value_id = format!("{id}-value");
    let label: SharedString = label.into();
    let mut row = div().flex().items_center().gap(SPACE_1).min_w_0();
    row = row.child(text(label, TYPE_BODY, if active { t.text } else { t.muted }).flex_shrink_0());
    if !values.is_empty() {
        let mut value = div().id(ElementId::Name(value_id.clone().into())).debug_selector(move || value_id.clone()).flex().items_center().gap(SPACE_1).min_w_0().overflow_hidden();
        for part in values {
            value = value.child(mono(part.text, TYPE_SMALL, part.colour).flex_shrink_0().whitespace_nowrap());
        }
        row = row.child(value);
    }
    div()
        .id(ElementId::Name(id.clone().into()))
        .debug_selector(move || id.clone())
        .h_full()
        .flex()
        .flex_col()
        .cursor_pointer()
        .hover(|s| s.bg(t.panel))
        .child(div().flex_1().flex().items_center().px(SPACE_2).child(row))
        .child(div().flex_shrink_0().h(px(2.)).w_full().bg(if active { t.accent } else { transparent_black() }))
}

// ---- the needs-you card -----------------------------------------------------

/// A card of things that need the person: a tinted surface, one row per item. `colour` is
/// the card's meaning (bad for a blocker, warn for a question).
pub fn needs_card(colour: Hsla, t: &Theme) -> Div {
    div().w_full().rounded_md().overflow_hidden().bg(t.tint(colour, 0.07)).border_1().border_color(t.tint(colour, 0.24))
}

/// The finding card is the needs-you card; the name says what it holds on the review screen.
pub fn finding_card(colour: Hsla, t: &Theme) -> Div {
    needs_card(colour, t)
}

/// A card's header: its title on the left and the fold or the count on the right. The caller
/// adds the click and the words.
pub fn card_header(colour: Hsla, t: &Theme) -> Div {
    div().flex().items_center().gap(SPACE_2).px(SPACE_3).py(SPACE_2).border_b_1().border_color(t.tint(colour, 0.20))
}

/// One finding's row in the card: the mark and the headline, opening to its detail. `id` is
/// the whole row's name; the caller adds the children and the click.
pub fn finding_row(id: &str, colour: Hsla, open: bool, t: &Theme) -> Stateful<Div> {
    div()
        .id(ElementId::Name(format!("finding-{id}").into()))
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .px(SPACE_3)
        .py(SPACE_2)
        .border_t_1()
        .border_color(t.tint(colour, 0.20))
        .cursor_pointer()
        .when(open, |d| d.bg(t.bg))
}

// ---- buttons ----------------------------------------------------------------

/// A button of the set: one box, one label, the pointer over it; the three weights differ in
/// colour only, never in size, so a row of actions lines up.
fn button(prefix: &str, label: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let s: SharedString = label.into();
    div()
        .id(ElementId::Name(format!("{prefix}-{}", s.as_ref()).into()))
        .flex()
        .items_center()
        .px(SPACE_3)
        .py(SPACE_1)
        .rounded_md()
        .border_1()
        .text_size(TYPE_BODY)
        .line_height(LINE_BODY)
        .bg(t.panel)
        .border_color(t.line)
        .text_color(t.text)
        .cursor_pointer()
        .child(record::wrap(s.clone(), s))
}

/// The one action of a screen: filled, white on the accent.
pub fn primary(label: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    button("primary", label, t).bg(t.accent).border_color(t.accent).text_color(white())
}

/// Every other action: outlined, quiet, the same size as the primary.
pub fn secondary(label: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    button("secondary", label, t)
}

/// A danger action: the secondary weight in the bad colour. It never acts on one click: the
/// caller opens the confirmation step (the reject sheet) and only that acts.
pub fn danger(label: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    button("danger", label, t).text_color(t.bad).border_color(t.tint(t.bad, 0.5))
}

/// A one-line tooltip for a control whose short word needs a sentence behind it. Like
/// `parts::Tip`, it tells the live pages when it shows and when it is gone (`parts::tip`).
pub struct Tip {
    text: SharedString,
    live: Option<futures::channel::mpsc::UnboundedSender<crate::state::Msg>>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(SPACE_2)
            .py(SPACE_1)
            .rounded_md()
            .bg(rgb(0x333333))
            .text_size(TYPE_SMALL)
            .line_height(LINE_SMALL)
            .text_color(white())
            .child(record::wrap(self.text.clone(), self.text.clone()))
    }
}

impl Drop for Tip {
    fn drop(&mut self) {
        crate::ui::live::tooltip_gone(&self.live);
    }
}

/// The tooltip view for `text`, as the `.tooltip(...)` builders take it (`parts::tip`).
pub fn tip(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
    let live = crate::ui::live::tooltip_shown(cx);
    cx.new(|_| Tip { text: text.into(), live }).into()
}

pub const BOT_MARK: Pixels = px(8.);

pub fn bot_mark(mark: Mark, colour: Hsla, size: Pixels) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let outline = mark.outline();
            let at = |unit: (f32, f32)| point(bounds.left() + size * unit.0, bounds.top() + size * unit.1);
            let mut path = if mark.hollow() { PathBuilder::stroke(size * 0.2) } else { PathBuilder::fill() };
            path.move_to(at(outline[0]));
            for unit in &outline[1..] {
                path.line_to(at(*unit));
            }
            path.close();
            match path.build() {
                Ok(path) => window.paint_path(path, colour),
                Err(_) => window.paint_quad(fill(bounds, colour)),
            }
            record::mark_coloured(format!("bot-mark-{}", mark.name()), bounds, Some(colour));
        },
    )
    .size(size)
    .flex_shrink_0()
}

pub const BOT_AVATAR_MARK: Pixels = px(14.);

pub fn bot_avatar(look: Look, t: &Theme) -> Div {
    div().flex_shrink_0().size(px(28.)).flex().items_center().justify_center().child(bot_mark(look.mark, t.bot_colour(look.colour), BOT_AVATAR_MARK))
}

pub fn bot_named(look: Look, name: impl Into<SharedString>, size: Pixels, t: &Theme) -> Div {
    let colour = t.bot_colour(look.colour);
    div().flex().items_center().gap(SPACE_1).flex_shrink_0().child(bot_mark(look.mark, colour, BOT_MARK)).child(text(name, size, colour).whitespace_nowrap())
}
