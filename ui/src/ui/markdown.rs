//! Markdown as GPUI elements: paragraphs and headings as one wrapping styled text with
//! highlights and clickable links, lists with markers, code blocks with a Copy control,
//! quotes with a bar, rules, tables as a grid of natural column widths that scrolls sideways
//! when it is wider than its column. Everything here is drawing; the tree comes from
//! `sandbar_ui_core::markdown`.
//!
//! Width: prose (paragraphs, headings, lists, quotes, rules) is given at most the measure
//! the caller names, at the column's left edge (the column itself is left-aligned after the
//! sidebar), so a line stays readable however wide the pane is; code blocks and tables take
//! the column's full width. A caller that names no measure (the task description, the
//! knowledge reader) lays everything out at the column's width.
//!
//! A chat reply's Copy control is an `aside` the caller hands in: it goes to the right of
//! the reply's first block (prose: its measure box; code and tables: their full-width box),
//! pinned at the box's top right corner `COPY_GAP` pixels past its right edge, so it is
//! outside the text's measure and never over text; the block's own box (the caller's) extends
//! over that room, so the control is hovered with the block.
//!
//! In the chat (`live`, the transcript's pages), a top-level fenced `html` block is a live
//! page: its place while it is live, its card otherwise (`ui::live::block`).

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::markdown::{Block, Inline};
use crate::state::now_ms;
use crate::strings;
use crate::ui::app::Shell;
use crate::ui::parts::*;
use crate::ui::record;
use crate::ui::theme::Theme;
use crate::ui::selection::{self, BlockCursor};

/// The heading sizes by level.
const HEADING: [f32; 6] = [20., 17., 15.5, 14.5, 13.5, 13.];

/// The measure of a prose block in the chat, at the column's left edge: about 97 characters
/// of 14 px prose in the system face (English prose there is about 6.4 px a character), so
/// a line stays readable however wide the pane is.
pub const PROSE_MEASURE: Pixels = px(620.);

/// The room a block keeps to the right of its text for the message's Copy control: the
/// gap and the control itself ("Copied" is the wider word). The pane's right gutter is at
/// least this wide, so the control is never clipped when the column is narrower than the
/// measure.
pub const COPY_GAP: f32 = 6.;
pub const COPY_ROOM: f32 = 62.;

/// The text face the window sets on its root, and the monospace one.
const UI_FONT: &str = ".AppleSystemUIFont";
const MONO_FONT: &str = "Menlo";

/// A table cell's padding on each side, and the hairline between two columns.
const CELL_PAD: f32 = 8.;
const CELL_RULE: f32 = 1.;
/// A column is never narrower than this many characters of its own face, nor wider than
/// `CELL_MAX` of content: a longer cell wraps, at the table's line height.
const CELL_MIN_CHARS: usize = 6;
const CELL_MAX: f32 = 320.;
const CELL_SIZE: f32 = 12.5;
/// The table's line height: a wrapped cell keeps a readable rhythm (a test reads it).
pub const CELL_LEADING: f32 = 18.;
/// The width of the shade at the right edge of a table that has more to the right.
pub const SHADE_WIDTH: f32 = 28.;

pub fn render(blocks: &[Block], size: f32, color: Hsla, measure: Option<Pixels>, t: &Theme, app: &Shell, window: &mut Window, cx: &mut Context<Shell>, key: &str) -> Vec<AnyElement> {
    render_blocks(blocks, size, color, measure, t, app, window, cx, key, &mut None, None, None)
}

/// Render with drag selection: each text block gets a selection overlay and the next
/// document block index (the order matches `sandbar_ui_core::selection::document`).
/// `aside` (a chat reply's Copy control) is placed to the right of the first block, at its
/// top, outside the text's measure. With `live` (the chat), a top-level ```html fence is a
/// live page: its place, or its card.
#[allow(clippy::too_many_arguments)]
pub fn render_selected(blocks: &[Block], size: f32, color: Hsla, measure: Option<Pixels>, t: &Theme, app: &Shell, window: &mut Window, cx: &mut Context<Shell>, key: &str, ui: &selection::SelectionHandle, start: usize, aside: Option<AnyElement>, live: Option<&crate::ui::live::Drawing>) -> Vec<AnyElement> {
    let mut cursor = BlockCursor { ui: ui.clone(), next: start };
    render_blocks(blocks, size, color, measure, t, app, window, cx, key, &mut Some(&mut cursor), aside, live)
}

/// Prose at the measure, at the column's left edge; `None` lays it out at the column's
/// width. With an `aside` (the reply's Copy control, positioned by its own `absolute`
/// style), the measure box is the one it is positioned against: to the right of the measure,
/// at its top, over no text.
fn in_measure(measure: Option<Pixels>, block: impl IntoElement, aside: Option<AnyElement>) -> AnyElement {
    match measure {
        Some(m) => div().w_full().min_w_0().child(div().w_full().max_w(m).min_w_0().when(aside.is_some(), |d| d.relative()).child(block).children(aside)).into_any_element(),
        None => block.into_any_element(),
    }
}

/// A full-width block (code, a table) with the `aside` to the right of its box, at its top:
/// the block's own box clips (rounded corners), so a wrapper holds both.
fn with_aside(block: impl IntoElement, aside: AnyElement) -> AnyElement {
    div().relative().w_full().min_w_0().child(block).children(Some(aside)).into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_blocks(blocks: &[Block], size: f32, color: Hsla, measure: Option<Pixels>, t: &Theme, app: &Shell, window: &mut Window, cx: &mut Context<Shell>, key: &str, cursor: &mut Option<&mut BlockCursor>, mut aside: Option<AnyElement>, live: Option<&crate::ui::live::Drawing>) -> Vec<AnyElement> {
    let mut out = Vec::new();
    // The live pages of this part, in document order: the nth fenced `html` block of the top level.
    let live_prefix = live.and_then(|_| key.strip_prefix("md-")).map(|rest| format!("live-{rest}"));
    let mut html_n = 0usize;
    for (i, b) in blocks.iter().enumerate() {
        let k = format!("{key}-{i}");
        // The aside belongs to the first block only; the rest have no room to keep.
        let here = aside.take();
        out.push(match b {
            Block::Paragraph(inl) => {
                let text = crate::markdown::plain(inl);
                let inner = div().min_w_0().text_size(px(size)).text_color(color).child(styled(inl, ElementId::Name(k.into()), t, cx));
                in_measure(measure, selection::leaf(cursor, text, size, size * 1.5, inner), here)
            }
            Block::Heading(n, inl) => {
                let hs = HEADING[(*n as usize - 1).min(5)];
                let text = crate::markdown::plain(inl);
                let inner = div().min_w_0().text_size(px(hs)).font_weight(FontWeight::BOLD).text_color(color).mt_2().child(styled(inl, ElementId::Name(k.into()), t, cx));
                in_measure(measure, selection::leaf(cursor, text, hs, hs * 1.5, inner), here)
            }
            Block::List { ordered, start, items } => in_measure(measure, list(*ordered, *start, items, size, color, t, app, window, cx, &k, cursor), here),
            Block::Code { lang, text } => {
                // A fenced `html` block of the chat is a page of the transcript: live, its
                // place; otherwise its card. (A fence inside a list or a quote is code, as before.)
                let page = match (live, live_prefix.as_deref(), lang.as_deref()) {
                    (Some(d), Some(prefix), Some(l)) if l.eq_ignore_ascii_case("html") => {
                        let n = html_n;
                        html_n += 1;
                        crate::ui::live::is_page(d.blocks, prefix, n)
                    }
                    _ => None,
                };
                let block = match (page, live) {
                    (Some(key), Some(d)) => crate::ui::live::block(d, &key, text, 12., 18., cursor, t, cx),
                    _ => code(&k, lang.as_deref(), text, t, app, cx, cursor),
                };
                match here {
                    // The block's own box clips (rounded corners), so the aside is a wrapper's.
                    Some(aside) => with_aside(block, aside),
                    None => block,
                }
            }
            Block::Quote(bs) => in_measure(measure, div().flex().flex_col().gap_2().pl_3().border_l_2().border_color(t.line).children(render_blocks(bs, size, t.muted, None, t, app, window, cx, &k, cursor, None, None)), here),
            Block::Rule => in_measure(measure, div().h(px(1.)).bg(t.line).my_2(), here),
            Block::Table { rows } => match here {
                Some(aside) => with_aside(table(rows, t, app, window, cx, &k, cursor), aside),
                None => table(rows, t, app, window, cx, &k, cursor),
            },
        });
    }
    out
}

/// The inline spans as one text: a flat string, a highlight per leaf run (nested spans
/// merge their styles) and the link ranges for clicks.
fn styled(inl: &[Inline], id: ElementId, t: &Theme, _cx: &mut Context<Shell>) -> record::Recorded<InteractiveText> {
    let mut text = String::new();
    let mut runs: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    let mut links: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    flatten(inl, &mut text, &mut runs, &mut links, &[], t);
    let ranges: Vec<std::ops::Range<usize>> = links.iter().map(|(r, _)| r.clone()).collect();
    let urls: Vec<String> = links.into_iter().map(|(_, u)| u).collect();
    let shown: SharedString = text.clone().into();
    record::wrap(shown, InteractiveText::new(id, StyledText::new(text).with_highlights(runs)).on_click(ranges, move |ix, _, cx| {
        if let Some(url) = urls.get(ix) {
            cx.open_url(url);
        }
    }))
}

#[allow(clippy::needless_pass_by_value)]
fn flatten(inl: &[Inline], text: &mut String, runs: &mut Vec<(std::ops::Range<usize>, HighlightStyle)>, links: &mut Vec<(std::ops::Range<usize>, String)>, stack: &[HighlightStyle], t: &Theme) {
    let merged = |extra: Option<HighlightStyle>| stack.iter().chain(extra.iter()).fold(HighlightStyle::default(), |a, b| a.highlight(*b));
    for x in inl {
        match x {
            Inline::Text(s) => {
                let start = text.len();
                text.push_str(s);
                runs.push((start..text.len(), merged(None)));
            }
            Inline::Code(s) => {
                let start = text.len();
                text.push_str(s);
                runs.push((start..text.len(), merged(Some(HighlightStyle { color: Some(t.accent), background_color: Some(t.tint(t.accent, 0.1)), ..Default::default() }))));
            }
            Inline::Break => text.push('\n'),
            Inline::Bold(k) => flatten(k, text, runs, links, &stack.iter().copied().chain([HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() }]).collect::<Vec<_>>(), t),
            Inline::Italic(k) => flatten(k, text, runs, links, &stack.iter().copied().chain([HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() }]).collect::<Vec<_>>(), t),
            Inline::Link { text: k, url } => {
                let start = text.len();
                flatten(k, text, runs, links, &stack.iter().copied().chain([HighlightStyle { color: Some(t.accent), underline: Some(UnderlineStyle { thickness: px(1.), color: Some(t.accent), wavy: false }), ..Default::default() }]).collect::<Vec<_>>(), t);
                links.push((start..text.len(), url.clone()));
            }
        }
    }
}

fn list(ordered: bool, start: u64, items: &[Vec<Block>], size: f32, color: Hsla, t: &Theme, app: &Shell, window: &mut Window, cx: &mut Context<Shell>, key: &str, cursor: &mut Option<&mut BlockCursor>) -> Div {
    let mut col = div().flex().flex_col().gap(px(2.));
    for (i, item) in items.iter().enumerate() {
        let n = start + i as u64;
        let marker: SharedString = if ordered { format!("{n}.").into() } else { "•".into() };
        col = col.child(
            div().flex().items_start().gap_2()
                .child(div().flex_shrink_0().w(px(24.)).text_size(px(size)).text_color(t.muted).text_right().child(record::wrap(marker.clone(), marker)).pt(px(1.)))
                // Already inside the measure: the item's blocks take the list's width.
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).children(render_blocks(item, size, color, None, t, app, window, cx, &format!("{key}-{i}"), cursor, None, None))),
        );
    }
    col
}

/// A code block: a header with the language and Copy, the lines in monospace on a tinted
/// background. Leading spaces become non-breaking ones so indentation survives layout.
/// It takes the column's full width.
fn code(key: &str, lang: Option<&str>, text: &str, t: &Theme, app: &Shell, cx: &mut Context<Shell>, cursor: &mut Option<&mut BlockCursor>) -> AnyElement {
    let copied = app.code_copied.as_ref().is_some_and(|(k, at)| k == key && now_ms() - *at < crate::ui::chat::FLASH_MS);
    let word = strings::t(if copied { "copy.copied" } else { "copy.copy" });
    let shown: SharedString = text.lines().map(keep_indent).collect::<Vec<_>>().join("\n").into();
    let text2: SharedString = text.to_owned().into();
    let key2 = key.to_owned();
    let content = div().whitespace_normal().child(record::wrap(shown.clone(), shown));
    let content = selection::leaf(cursor, text.to_owned(), 12., 18., content);
    let body = div().px_3().py_2().font_family(MONO_FONT).text_size(px(12.)).text_color(t.text).child(content);
    div().flex().flex_col().w_full().min_w_0().rounded_lg().border_1().border_color(t.line).bg(t.panel).overflow_hidden()
        .debug_selector(|| format!("code-{key}"))
        .child(
            div().flex().items_center().gap_2().pl_3().pr_1().py_1().border_b_1().border_color(t.line)
                .children(lang.filter(|l| !l.is_empty()).map(|l| mono(l.to_owned()).text_color(t.muted)))
                .child(div().flex_1())
                .child(
                    div()
                        .id(ElementId::Name(format!("code-copy-{key}").into()))
                        .px_2()
                        .py(px(2.))
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.bg))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.copy_code(&key2, text2.as_ref(), cx);
                        }))
                        .child(label(word, px(11.), t.muted)),
                ),
        )
        .child(body)
        .into_any_element()
}

/// A line with its leading spaces as U+00A0 (the text layout keeps them).
fn keep_indent(l: &str) -> String {
    let n = l.len() - l.trim_start_matches(' ').len();
    format!("{}{}", "\u{00a0}".repeat(n), &l[n..])
}

/// The face a cell is set in: monospace when its content is code or a number.
fn cell_face(cell: &[Inline]) -> &'static str {
    if crate::markdown::cell_mono(cell) { MONO_FONT } else { UI_FONT }
}

/// The width of `text` set in `face` at `size` px: the widest of its lines (a hard break
/// inside a cell), as the text system lays it out (its layout cache serves repeats); bold
/// for the header row.
fn text_width(window: &Window, text: &str, face: &'static str, bold: bool, size: f32) -> f32 {
    let mut font = font(face);
    font.weight = if bold { FontWeight::BOLD } else { FontWeight::NORMAL };
    text.split('\n')
        .filter(|l| !l.is_empty())
        .map(|line| {
            let run = TextRun { len: line.len(), font: font.clone(), color: black(), background_color: None, underline: None, strikethrough: None };
            f32::from(window.text_system().shape_line(line.to_owned().into(), px(size), &[run], None).width)
        })
        .fold(0., f32::max)
}

/// A table: a header with "Copy as Markdown", then the grid in a box that scrolls sideways
/// when the table is wider than its column, with a shade at its right edge while more is
/// to the right. Each column is as wide as its widest cell in the face that cell is set in
/// (never under six characters; a cell past the cap wraps at the table's line height); the
/// header row is bold over a hairline, the rows alternate a tint. The wheel over the table
/// scrolls it (a plain wheel, shift-wheel or a trackpad's sideways swipe): a table that can
/// move keeps the wheel to itself, one that cannot lets it through to the chat.
fn table(rows: &[Vec<Vec<Inline>>], t: &Theme, app: &Shell, window: &Window, cx: &mut Context<Shell>, key: &str, cursor: &mut Option<&mut BlockCursor>) -> AnyElement {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    // The content width of each column: the widest cell (the header in bold), at least six
    // characters of the widest face in the column, at most the cap.
    let widths: Vec<f32> = (0..cols)
        .map(|c| {
            let cells: Vec<(usize, &[Inline])> = rows.iter().enumerate().filter_map(|(r, row)| row.get(c).map(|cell| (r, cell.as_slice()))).collect();
            let six = cells.iter().fold(0f32, |w, (_, cell)| w.max(text_width(window, &"0".repeat(CELL_MIN_CHARS), cell_face(cell), false, CELL_SIZE)));
            let widest = cells.iter().fold(0f32, |w, (r, cell)| w.max(text_width(window, &crate::markdown::plain(cell), cell_face(cell), *r == 0, CELL_SIZE)));
            six.max(widest).min(CELL_MAX)
        })
        .collect();
    // A cell's box: its content, the padding on both sides, and the hairline to its right
    // (the last column has none: the box's own border is there).
    let box_width = |c: usize| widths[c] + 2. * CELL_PAD + if c + 1 < cols { CELL_RULE } else { 0. };
    let total: f32 = (0..cols).map(box_width).sum();
    let mut grid = div().flex().flex_col().text_size(px(CELL_SIZE)).line_height(px(CELL_LEADING));
    for (r, cells) in rows.iter().enumerate() {
        let header = r == 0;
        // Header over a tint, then the rows alternating the background and the tint.
        let mut row = div().flex().bg(if header || r % 2 == 0 { t.panel } else { t.bg });
        if header {
            row = row.border_b_1().border_color(t.line).font_weight(FontWeight::BOLD);
        }
        for (c, cell) in cells.iter().enumerate() {
            let inner = div().min_w_0().text_color(t.text).font_family(cell_face(cell)).child(styled(cell, ElementId::Name(format!("{key}-{r}-{c}").into()), t, cx));
            let inner = selection::leaf(cursor, crate::markdown::plain(cell), CELL_SIZE, CELL_LEADING, inner);
            row = row.child(div().w(px(box_width(c))).px(px(CELL_PAD)).py(px(5.)).whitespace_normal().child(inner));
        }
        grid = grid.child(row);
    }
    // The box the table scrolls in, and what it has scrolled: GPUI's own scroll container
    // (tracked by a handle kept on the shell, so a table keeps its place across frames).
    let handle = app.table_scroll(key);
    let shade = t.shade;
    let scroll = div()
        .id(ElementId::Name(format!("table-{key}").into()))
        .debug_selector(|| format!("table-{key}"))
        .overflow_x_scroll()
        .track_scroll(&handle)
        .on_scroll_wheel({
            let handle = handle.clone();
            move |ev: &ScrollWheelEvent, window: &mut Window, cx: &mut App| {
                // An element's own scroll container is painted after its listeners, so in the
                // bubble phase it has run first and the offset has already moved by the delta
                // (a plain wheel is taken as a sideways one here, as GPUI does for a box that
                // scrolls only sideways). Did that move it, within its bounds? Then the table
                // took the wheel; else the chat list under it scrolls.
                let d = ev.delta.pixel_delta(window.line_height());
                let dx = if d.x.is_zero() { d.y } else { d.x };
                let max = handle.max_offset().width;
                let after = handle.offset().x;
                let before = after - dx;
                if before.clamp(-max, px(0.)) != after.clamp(-max, px(0.)) {
                    cx.stop_propagation();
                }
            }
        })
        .child(div().debug_selector(|| format!("table-content-{key}")).w(px(total)).flex_shrink_0().child(grid));
    // The Copy control's word, as the code block's: "Copied" for a moment after a click.
    let copied = app.code_copied.as_ref().is_some_and(|(k, at)| k == key && now_ms() - *at < crate::ui::chat::FLASH_MS);
    let word = strings::t(if copied { "copy.copied" } else { "copy.markdown" });
    let key2 = key.to_owned();
    let markdown: SharedString = crate::markdown::table_markdown(rows).into();
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(t.line)
        .bg(t.bg)
        .overflow_hidden()
        .child(
            div().flex().items_center().gap_2().pl_3().pr_1().py_1().border_b_1().border_color(t.line).bg(t.panel)
                .child(div().flex_1())
                .child(
                    div()
                        .id(ElementId::Name(format!("table-copy-{key}").into()))
                        .debug_selector(move || format!("table-copy-{key}"))
                        .px_2()
                        .py(px(2.))
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.bg))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.copy_code(&key2, markdown.as_ref(), cx);
                        }))
                        .child(label(word, px(11.), t.muted)),
                ),
        )
        .child(
            // The scrolling box and, over its right edge, the shade that says more is to
            // the right (outside the box, so it does not scroll with the table). It is
            // decided and painted in the paint pass, after the box has laid itself out, so
            // the first frame that shows a wide table shows the shade too.
            div().relative().min_w_0().child(scroll).child(
                canvas(
                    |_, _, _| (),
                    {
                        let handle = handle.clone();
                        let key = key.to_owned();
                        move |bounds, _, window, _| {
                            let max = handle.max_offset().width;
                            let more_right = f32::from(max) > 0. && f32::from(handle.offset().x) > -f32::from(max) + 0.5;
                            if more_right {
                                window.paint_quad(fill(bounds, linear_gradient(90., linear_color_stop(transparent_black(), 0.), linear_color_stop(shade, 1.))));
                                // Named for a test: the frame says the shade was drawn, and where.
                                record::mark(format!("table-shade-{key}"), bounds);
                            }
                        }
                    },
                )
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(px(SHADE_WIDTH)),
            ),
        )
        .into_any_element()
}

impl Shell {
    /// Copy a code block's text (or a table's Markdown) and say so on its control for a moment.
    pub fn copy_code(&mut self, key: &str, text: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        self.code_copied = Some((key.to_owned(), now_ms()));
        cx.notify();
    }

    /// The scroll handle of the table drawn under `key`: made the first time the table is
    /// drawn, kept after, so the table keeps its place and its shade knows how far it is.
    pub fn table_scroll(&self, key: &str) -> ScrollHandle {
        self.table_scrolls.borrow_mut().entry(key.to_owned()).or_insert_with(ScrollHandle::new).clone()
    }
}
