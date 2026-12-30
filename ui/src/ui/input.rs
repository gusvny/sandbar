//! A text field from GPUI's input example, grown into a composer: single-line for the
//! sheets, multi-line for chat (wraps, grows to `max_lines`, then scrolls inside itself).
//! Enter sends, Shift+Enter breaks the line, Enter during an input method's composition
//! only confirms the candidate. Escape is passed on to the window. Decisions are in
//! `sandbar_ui_core::composer`; this file only draws.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use crate::composer::{self, EnterOutcome};
use crate::ui::record;
use unicode_segmentation::UnicodeSegmentation;

fn snap_to_char_boundary(s: &str, offset: usize) -> usize {
    let mut i = offset.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

pub(crate) fn sanitize_range(s: &str, range: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let start = snap_to_char_boundary(s, range.start);
    let end = snap_to_char_boundary(s, range.end);
    if start <= end { start..end } else { start..start }
}

pub(crate) fn without_unwinding<R>(body: impl FnOnce() -> R) -> Option<R> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).ok()
}

actions!(
    field,
    [Backspace, Delete, Left, Right, SelectLeft, SelectRight, SelectAll, Home, End, Paste, Cut, Copy, Submit, Newline, EscapeKey]
);

/// The one line height the field lays out, shapes and paints with (the rendered field sets
/// the same number). Keeping it in one place is what stops the box from drifting a pixel.
const LINE_HEIGHT: f32 = 24.;

pub struct TextField {
    pub focus_handle: FocusHandle,
    content: String,
    pub placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    multiline: bool,
    max_lines: usize,
    /// The paragraphs as last shaped (one per hard newline), each wrapped at the width.
    last_layout: Vec<WrappedLine>,
    /// Byte offset in `content` where each paragraph of `last_layout` starts.
    last_starts: Vec<usize>,
    /// Rows of text at the last paint; the next layout measures the new text at the same
    /// width so a soft wrap changes the height in the frame where the text changed.
    last_rows: usize,
    /// The width the text was shaped at in the last paint.
    last_width: f32,
    /// How far the text was pushed up at the last paint (the cursor stays in view).
    last_scroll: f32,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    pub on_submit: Option<Rc<dyn Fn(&str, &mut Window, &mut Context<TextField>) + 'static>>,
    /// Called instead of copying when nothing is selected (the chat copies a message then).
    pub on_copy_empty: Option<Rc<dyn Fn(&mut Window, &mut App) + 'static>>,
    /// Asked first on Select All; returning true means the caller handled the key.
    pub on_select_all: Option<Rc<dyn Fn(&mut Window, &mut App) -> bool + 'static>>,
    /// Escape (bound in the field). When set, the key is the caller's; else it passes on.
    pub on_escape: Option<Rc<dyn Fn(&mut Window, &mut Context<TextField>) + 'static>>,
    /// Called after every change to the text (a filter field follows it live).
    pub on_change: Option<Rc<dyn Fn(&str, &mut Context<TextField>) + 'static>>,
    /// An image on the clipboard was pasted: the caller uploads it. The image goes in
    /// first; text in the same clipboard item follows as before.
    pub on_paste_image: Option<Rc<dyn Fn(gpui::Image, &mut Window, &mut Context<TextField>) + 'static>>,
}

impl TextField {
    /// A single-line field: Enter submits, pasted newlines become spaces.
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self::build(placeholder, false, 1, cx)
    }

    /// A composer: text wraps, the field grows with its content up to `max_lines` rows,
    /// Enter submits and Shift+Enter inserts a newline.
    pub fn new_multiline(placeholder: impl Into<SharedString>, max_lines: usize, cx: &mut Context<Self>) -> Self {
        Self::build(placeholder, true, max_lines, cx)
    }

    fn build(placeholder: impl Into<SharedString>, multiline: bool, max_lines: usize, cx: &mut Context<Self>) -> Self {
        TextField {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            multiline,
            max_lines,
            last_layout: Vec::new(),
            last_starts: Vec::new(),
            last_rows: 1,
            last_width: 0.0,
            last_scroll: 0.0,
            last_bounds: None,
            is_selecting: false,
            on_submit: None,
            on_copy_empty: None,
            on_select_all: None,
            on_escape: None,
            on_change: None,
            on_paste_image: None,
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.on_change.clone() {
            let text = self.content.clone();
            f(&text, cx);
        }
    }

    pub fn text(&self) -> String {
        self.content.clone()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.content != text {
            self.marked_range = None;
        }
        self.content = text.to_owned();
        self.selected_range = text.len()..text.len();
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.content.clear();
        self.selected_range = 0..0;
        cx.notify();
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx)
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.selected_range.end), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx)
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    /// Enter: send, or let the input method confirm its candidate when one is composing.
    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        match composer::enter_outcome("enter", false, self.marked_range.is_some()) {
            EnterOutcome::Send => {
                if let Some(f) = self.on_submit.clone() {
                    let text = self.content.clone();
                    f(&text, window, cx);
                } else {
                    // No handler on the field itself: the composer above handles Submit
                    // (the same path as its Send button), so let the action reach it.
                    cx.propagate();
                }
            }
            EnterOutcome::ConfirmComposition | EnterOutcome::Newline | EnterOutcome::Ignore => {}
        }
    }

    /// Shift+Enter: a newline in a composer, a submit in a single-line field.
    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        match composer::enter_outcome("enter", true, self.marked_range.is_some()) {
            EnterOutcome::Newline if self.multiline => self.replace_text_in_range(None, "\n", window, cx),
            EnterOutcome::Newline => self.submit_action(window, cx),
            _ => {}
        }
    }

    fn submit_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = self.on_submit.clone();
        if let Some(f) = f {
            let text = self.content.clone();
            f(&text, window, cx);
        }
    }

    /// Escape: the caller's when it wants the key (an inline editor cancels); otherwise the
    /// window's handlers see it (a sheet closes, a turn stops).
    fn escape(&mut self, _: &EscapeKey, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.on_escape.clone() {
            f(window, cx);
            return;
        }
        // Not the field's: the window's handlers see it (a sheet closes, a turn stops).
        cx.propagate();
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = true;
        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        // An image in the item goes to the caller first (the composer uploads it); any
        // text in the same item is pasted as before.
        let image = item.entries().iter().find_map(|e| match e {
            ClipboardEntry::Image(image) => Some(image.clone()),
            _ => None,
        });
        if let (Some(image), Some(f)) = (image, self.on_paste_image.clone()) {
            f(image, window, cx);
        }
        if let Some(text) = item.text() {
            let text = composer::pasted_text(&text, self.multiline);
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
        } else if let Some(f) = self.on_copy_empty.clone() {
            f(window, cx);
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected_range.clone()].to_string()));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    /// The text index under the mouse, counting the rows the field scrolled past.
    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let Some(bounds) = self.last_bounds.as_ref() else { return 0 };
        let lh = self.line_height();
        let local = position - bounds.origin + point(px(0.), px(self.last_scroll));
        if local.y < px(0.) {
            return 0;
        }
        let mut y = px(0.);
        for (i, para) in self.last_layout.iter().enumerate() {
            let rows = para.wrap_boundaries().len() + 1;
            let para_height = lh * rows as f32;
            if local.y < y + para_height || i + 1 == self.last_layout.len() {
                let in_para = point(local.x, local.y - y);
                let start = self.last_starts.get(i).copied().unwrap_or(0);
                return match para.closest_index_for_position(in_para, lh) {
                    Ok(ix) | Err(ix) => (start + ix).min(self.content.len()),
                };
            }
            y += para_height;
        }
        self.content.len()
    }

    fn line_height(&self) -> Pixels {
        px(LINE_HEIGHT)
    }

    /// The row (0-based over all rows) the cursor is on.
    fn cursor_row(&self, lines: &[WrappedLine], lh: Pixels) -> usize {
        let cursor = self.cursor_offset();
        let mut row = 0usize;
        let mut start = 0usize;
        for para in lines {
            let end = start + para.len();
            if cursor <= end {
                let y = para.position_for_index(cursor - start, lh).map(|p| p.y).unwrap_or(px(0.));
                return row + (y / lh).floor() as usize;
            }
            row += para.wrap_boundaries().len() + 1;
            start = end + 1;
        }
        row.saturating_sub(1)
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).rev().find_map(|(idx, _)| (idx < offset).then_some(idx)).unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content.grapheme_indices(true).find_map(|(idx, _)| (idx > offset).then_some(idx)).unwrap_or(self.content.len())
    }

    fn marked_fits(content: &str, marked: &Range<usize>) -> bool {
        marked.end <= content.len()
            && content.is_char_boundary(marked.start)
            && content.is_char_boundary(marked.end)
    }

    pub(crate) fn resolve_range(content: &str, explicit: Option<Range<usize>>, marked: Option<Range<usize>>, selected: Range<usize>) -> Range<usize> {
        let raw = explicit
            .or_else(|| marked.filter(|m| Self::marked_fits(content, m)))
            .unwrap_or(selected);
        sanitize_range(content, raw)
    }

    fn safe_range(&self, range_utf16: Option<&Range<usize>>) -> Range<usize> {
        Self::resolve_range(&self.content, range_utf16.map(|r| self.range_from_utf16(r)), self.marked_range.clone(), self.selected_range.clone())
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(&mut self, range_utf16: Range<usize>, actual_range: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        without_unwinding(|| {
            let range = sanitize_range(&self.content, self.range_from_utf16(&range_utf16));
            actual_range.replace(self.range_to_utf16(&range));
            self.content[range].to_string()
        })
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        without_unwinding(|| UTF16Selection { range: self.range_to_utf16(&self.selected_range), reversed: self.selection_reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        without_unwinding(|| {
            self.marked_range
                .as_ref()
                .filter(|marked| Self::marked_fits(&self.content, marked))
                .map(|range| self.range_to_utf16(range))
        })
        .flatten()
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        let _ = without_unwinding(|| self.marked_range = None);
    }

    fn replace_text_in_range(&mut self, range_utf16: Option<Range<usize>>, new_text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let _ = without_unwinding(|| {
            let range = self.safe_range(range_utf16.as_ref());
            self.content = (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..]).into();
            self.selected_range = range.start + new_text.len()..range.start + new_text.len();
            self.marked_range.take();
        });
        // The next layout measures this text at the field's real width; counting only the
        // hard newlines here is what used to make the box jump a frame late.
        let _ = without_unwinding(|| {
            self.changed(cx);
            cx.notify();
        });
    }

    fn replace_and_mark_text_in_range(&mut self, range_utf16: Option<Range<usize>>, new_text: &str, _new_selected_range_utf16: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let _ = without_unwinding(|| {
            let range = self.safe_range(range_utf16.as_ref());
            self.content = (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..]).into();
            self.marked_range = if new_text.is_empty() { None } else { Some(range.start..range.start + new_text.len()) };
            self.selected_range = range.start + new_text.len()..range.start + new_text.len();
            cx.notify();
        });
    }

    fn bounds_for_range(&mut self, range_utf16: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        without_unwinding(|| -> Option<Bounds<Pixels>> {
            let range = sanitize_range(&self.content, self.range_from_utf16(&range_utf16));
            let lh = self.line_height();
            let mut y = px(0.) - px(self.last_scroll);
            let mut start = 0usize;
            for para in self.last_layout.iter() {
                let end = start + para.len();
                if range.start <= end {
                    let a = para.position_for_index((range.start - start).min(para.len()), lh)?;
                    let b = para.position_for_index((range.end - start).min(para.len()), lh)?;
                    let top = bounds.top() + y + a.y.min(b.y);
                    let bottom = top + lh;
                    return Some(Bounds::from_corners(point(bounds.left() + a.x, top), point(bounds.left() + b.x, bottom)));
                }
                y += lh * (para.wrap_boundaries().len() + 1) as f32;
                start = end + 1;
            }
            None
        })
        .flatten()
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        without_unwinding(|| Some(self.offset_to_utf16(self.index_for_mouse_position(point)))).flatten()
    }
}

/// How many visual rows `text` takes at `wrap_width`, shaped the same way prepaint shapes
/// it (including soft wraps).
fn shaped_rows(window: &mut Window, text: &str, wrap_width: Pixels) -> usize {
    if text.is_empty() {
        return 1;
    }
    let style = window.text_style();
    let run = TextRun { len: text.len(), font: style.font(), color: style.color, background_color: None, underline: None, strikethrough: None };
    let font_size = style.font_size.to_pixels(window.rem_size());
    window
        .text_system()
        .shape_text(SharedString::from(text.to_owned()), font_size, &[run], Some(wrap_width), None)
        .map(|lines| lines.iter().map(|l| l.wrap_boundaries().len() + 1).sum::<usize>().max(1))
        .unwrap_or(1)
}

struct FieldElement {
    field: Entity<TextField>,
}

struct PrepaintState {
    quads: Vec<PaintQuad>,
    lines: Vec<(WrappedLine, Point<Pixels>)>,
}

impl IntoElement for FieldElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for FieldElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    /// The text is measured at the width of the last paint before the height is asked for:
    /// a soft wrap changes the field's height in the same frame the text changes.
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut gpui::App) -> (LayoutId, ()) {
        // Measure the text at the width of the previous paint before asking for a height:
        // a line that wrapped or unwrapped changes the height once, in this frame.
        let (multiline, max_lines, rows) = {
            let field = self.field.read(cx);
            let rows = if field.multiline {
                let width = field.last_width;
                if width > 0.0 {
                    shaped_rows(window, &field.content, px(width))
                } else {
                    field.last_rows
                }
            } else {
                1
            };
            (field.multiline, field.max_lines, rows)
        };
        self.field.update(cx, |f, _| f.last_rows = rows);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = if multiline {
            px(composer::composer_height(rows, max_lines, LINE_HEIGHT)).into()
        } else {
            px(LINE_HEIGHT).into()
        };
        style.min_size.width = px(0.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut gpui::App) -> PrepaintState {
        let field = self.field.read(cx);
        let style = window.text_style();
        let (display_text, text_color): (SharedString, Hsla) = if field.content.is_empty() {
            (field.placeholder.clone(), gpui::black().opacity(0.35).blend(style.color))
        } else {
            (field.content.clone().into(), style.color)
        };
        let run = TextRun { len: display_text.len(), font: style.font(), color: text_color, background_color: None, underline: None, strikethrough: None };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let lh = px(LINE_HEIGHT);
        let wrap_width = if field.multiline { Some(bounds.size.width) } else { None };
        let lines: Vec<WrappedLine> = window.text_system().shape_text(display_text.clone(), font_size, &[run], wrap_width, None).map(|v| v.into_iter().collect()).unwrap_or_default();
        let rows: usize = lines.iter().map(|l| l.wrap_boundaries().len() + 1).sum();
        let cursor_row = field.cursor_row(&lines, lh);
        let scroll = if field.multiline { px(composer::scroll_offset(cursor_row, rows, field.max_lines, f32::from(lh))) } else { px(0.) };

        let mut quads = Vec::new();
        let mut origins = Vec::new();
        let mut y = -scroll;
        let mut start = 0usize;
        for line in lines.iter() {
            let origin = point(bounds.left(), bounds.top() + y);
            origins.push((line.clone(), origin));
            let para_len = line.len();
            let sel = field.selected_range.clone();
            if !sel.is_empty() && sel.start <= start + para_len && sel.end >= start {
                let a = line.position_for_index(sel.start.saturating_sub(start).min(para_len), lh).unwrap_or(point(px(0.), px(0.)));
                let b = line.position_for_index((sel.end - start).min(para_len), lh).unwrap_or(point(px(0.), px(0.)));
                let row_a = (a.y / lh).floor() as i32;
                let row_b = (b.y / lh).floor() as i32;
                let full_w = bounds.size.width;
                for r in row_a..=row_b {
                    let x0 = if r == row_a { a.x } else { px(0.) };
                    let x1 = if r == row_b { b.x } else { full_w };
                    quads.push(fill(Bounds::from_corners(point(origin.x + x0, origin.y + lh * r as f32), point(origin.x + x1.max(x0), origin.y + lh * (r as f32 + 1.))), gpui::blue().opacity(0.3)));
                }
            }
            y += lh * (line.wrap_boundaries().len() + 1) as f32;
            start += para_len + 1;
        }
        let focused = field.focus_handle.is_focused(window);
        if focused && field.selected_range.is_empty() && !display_text.is_empty() {
            // The cursor sits at the caret, on its own row.
            let mut s = 0usize;
            let mut oy = -scroll;
            for line in lines.iter() {
                if let Some(p) = line.position_for_index(field.cursor_offset().saturating_sub(s).min(line.len()), lh) {
                    quads.push(fill(Bounds::new(point(bounds.left() + p.x, bounds.top() + oy + p.y), size(px(2.), lh)), text_color));
                    break;
                }
                oy += lh * (line.wrap_boundaries().len() + 1) as f32;
                s += line.len() + 1;
            }
        }
        PrepaintState { quads, lines: origins }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), prepaint: &mut PrepaintState, window: &mut Window, cx: &mut gpui::App) {
        let focus_handle = self.field.read(cx).focus_handle.clone();
        // What the field shows, for a test reading the rendered frame: its text, or the
        // placeholder while it is empty.
        {
            let f = self.field.read(cx);
            let shown = if f.content.is_empty() { f.placeholder.to_string() } else { f.content.clone() };
            record::push(shown, bounds, None);
        }
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.field.clone()), cx);
        let mut lines = std::mem::take(&mut prepaint.lines);
        let changed = self.field.update(cx, |f, _| {
            let rows: usize = lines.iter().map(|(l, _)| l.wrap_boundaries().len() + 1).sum();
            let mut starts = Vec::with_capacity(lines.len());
            let mut s = 0usize;
            for (l, _) in &lines { starts.push(s); s += l.len() + 1; }
            f.last_scroll = lines.first().map(|(_, o)| f32::from(bounds.top() - o.y).max(0.)).unwrap_or(0.);
            f.last_layout = lines.iter().map(|(l, _)| l.clone()).collect();
            f.last_starts = starts;
            f.last_bounds = Some(bounds);
            f.last_width = f32::from(bounds.size.width);
            let changed = rows != f.last_rows;
            f.last_rows = rows;
            changed
        });
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for quad in prepaint.quads.drain(..) {
                window.paint_quad(quad);
            }
            while let Some((line, origin)) = lines.pop() {
                line.paint(origin, px(LINE_HEIGHT), TextAlign::Left, Some(bounds), window, cx).ok();
            }
        });
        if changed {
            self.field.update(cx, |_, cx| cx.notify());
        }
    }
}

impl Render for TextField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let multiline = self.multiline;
        div()
            .flex()
            .key_context("TextField")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::escape))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .line_height(px(LINE_HEIGHT))
            .text_size(px(14.))
            .px_2()
            .when(multiline, |d| d.py_1().overflow_hidden())
            .child(FieldElement { field: cx.entity() })
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextField")),
        KeyBinding::new("delete", Delete, Some("TextField")),
        KeyBinding::new("left", Left, Some("TextField")),
        KeyBinding::new("right", Right, Some("TextField")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextField")),
        KeyBinding::new("shift-right", SelectRight, Some("TextField")),
        KeyBinding::new("cmd-a", SelectAll, Some("TextField")),
        KeyBinding::new("cmd-v", Paste, Some("TextField")),
        KeyBinding::new("cmd-c", Copy, Some("TextField")),
        KeyBinding::new("cmd-x", Cut, Some("TextField")),
        KeyBinding::new("home", Home, Some("TextField")),
        KeyBinding::new("end", End, Some("TextField")),
        KeyBinding::new("enter", Submit, Some("TextField")),
        KeyBinding::new("shift-enter", Newline, Some("TextField")),
    ]);
}

#[cfg(test)]
mod tests {
    use super::{sanitize_range, snap_to_char_boundary, TextField};


    #[test]
    fn range_past_end_clamps_to_content_len() {
        let s = "hello";
        assert_eq!(sanitize_range(s, 3..20), 3..5);
        assert_eq!(sanitize_range(s, 10..20), 5..5);
    }

    #[test]
    fn range_inside_multibyte_char_snaps_to_next_boundary() {
        let s = "é";
        assert_eq!(s.len(), 2);
        assert!(!s.is_char_boundary(1));
        let r = sanitize_range(s, 0..1);
        assert!(s.is_char_boundary(r.end));
        let _ = &s[r];
    }

    #[test]
    fn inverted_range_becomes_empty_at_start() {
        let s = "hello";
        let r = sanitize_range(s, 4..1);
        assert_eq!(r, 4..4);
    }

    #[test]
    fn stale_marked_range_is_dropped() {
        let short = "hi";
        let marked = Some(3..5usize);
        let selected = 0..2usize;
        let r = TextField::resolve_range(short, None, marked, selected);
        assert_eq!(r, 0..2);
    }

    #[test]
    fn ascii_letter_typed_into_empty_field_does_not_panic() {
        let content = "";
        let selected = 0..0usize;
        let r = TextField::resolve_range(content, None, None, selected);
        assert_eq!(r, 0..0);
        let result = content[0..r.start].to_owned() + "a" + &content[r.end..];
        assert_eq!(result, "a");
    }

    #[test]
    fn snap_at_char_boundary_is_identity() {
        let s = "résumé";
        assert_eq!(snap_to_char_boundary(s, 0), 0);
        assert_eq!(snap_to_char_boundary(s, 1), 1);
        assert_eq!(snap_to_char_boundary(s, 3), 3);
        assert_eq!(snap_to_char_boundary(s, s.len()), s.len());
    }
}
