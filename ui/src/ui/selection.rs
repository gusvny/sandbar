//! Drag selection over the chat transcript. The document and its byte offsets live in
//! `sandbar_ui_core::selection`; this file shapes each rendered block, registers where its
//! visual rows landed, turns a mouse position into a document point, and paints the
//! highlight behind the text. It follows the text mechanics `input.rs` already uses
//! (`WrappedLine`, `position_for_index`, `closest_index_for_position`).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::selection::{Doc, DocPoint, TextSelection};

pub type SelectionHandle = Rc<RefCell<SelectionUi>>;

pub fn new_handle() -> SelectionHandle {
    Rc::new(RefCell::new(SelectionUi::default()))
}

struct PlacedLine {
    line: WrappedLine,
    origin: Point<Pixels>,
    /// Byte offset in the block where this shaped line (hard paragraph) starts.
    start: usize,
}

struct PlacedBlock {
    block: usize,
    text: SharedString,
    text_len: usize,
    line_height: Pixels,
    bounds: Bounds<Pixels>,
    lines: Vec<PlacedLine>,
}

impl PlacedBlock {
    fn top(&self) -> Option<Pixels> {
        self.lines.first().map(|l| l.origin.y)
    }

    fn bottom(&self) -> Option<Pixels> {
        self.lines.last().map(|l| l.origin.y + self.line_height * (l.line.wrap_boundaries().len() + 1) as f32)
    }

    fn point(&self, position: Point<Pixels>) -> DocPoint {
        let Some(first) = self.lines.first() else {
            return DocPoint { block: self.block, offset: 0 };
        };
        // The line whose vertical span (with a little slack) holds the pointer; below the
        // last line the last one takes it, above the first the first one does.
        let mut chosen = &first.line;
        let mut chosen_origin = first.origin;
        let mut chosen_start = first.start;
        for l in &self.lines {
            let rows = l.line.wrap_boundaries().len() + 1;
            let bottom = l.origin.y + self.line_height * rows as f32;
            if position.y < bottom {
                chosen = &l.line;
                chosen_origin = l.origin;
                chosen_start = l.start;
                break;
            }
            chosen = &l.line;
            chosen_origin = l.origin;
            chosen_start = l.start;
        }
        let local = point(position.x - chosen_origin.x, position.y - chosen_origin.y);
        let ix = match chosen.closest_index_for_position(local, self.line_height) {
            Ok(ix) | Err(ix) => ix,
        };
        DocPoint { block: self.block, offset: (chosen_start + ix).min(self.text_len) }
    }
}

/// The selection over one transcript, plus the geometry of its last paint.
#[derive(Default)]
pub struct SelectionUi {
    /// The conversation as one document, shared with the frame that keeps it: a frame where
    /// only one item moved updates that item in place, and the selection reads the same
    /// document without a copy of it (261204-iS1F).
    pub doc: std::rc::Rc<std::cell::RefCell<Doc>>,
    /// The version of the document (the transcript fingerprint that last changed it): a new
    /// version drops a selection unless a drag is in progress.
    pub version: u64,
    pub range: Option<TextSelection>,
    anchor: Option<DocPoint>,
    pub dragging: bool,
    layouts: Vec<PlacedBlock>,
}

impl SelectionUi {
    /// The transcript changed. New content (or another session) drops a selection unless a
    /// drag is still in progress; a drag must not be pulled away by the list following it.
    pub fn set_document(&mut self, doc: std::rc::Rc<std::cell::RefCell<Doc>>, version: u64) {
        if self.version != version {
            self.doc = doc;
            self.version = version;
            if !self.dragging {
                self.range = None;
                self.anchor = None;
            }
        }
    }

    pub fn set_transcript_document(&mut self, doc: std::rc::Rc<std::cell::RefCell<Doc>>, version: u64, edits: &[crate::viewport::RowEdit]) {
        if self.version != version || !edits.is_empty() {
            let old_doc = self.doc.borrow();
            let new_doc = doc.borrow();
            if let Some(range) = self.range {
                self.range = crate::selection::remap_selection(&old_doc, &new_doc, range, edits);
            }
            if let Some(anchor) = self.anchor {
                self.anchor = crate::selection::remap_point(&old_doc, &new_doc, anchor, edits);
            }
        }
        self.doc = doc;
        self.version = version;
    }

    /// Start a frame's geometry afresh; each selectable block registers in prepaint.
    pub fn begin_frame(&mut self) {
        self.layouts.clear();
    }

    fn register(&mut self, block: usize, text: SharedString, bounds: Bounds<Pixels>, line_height: Pixels, lines: Vec<PlacedLine>) {
        let text_len = text.len();
        self.layouts.push(PlacedBlock { block, text, text_len, line_height, bounds, lines });
    }

    pub fn registered(&self) -> Vec<(usize, SharedString)> {
        self.layouts.iter().map(|b| (b.block, b.text.clone())).collect()
    }

    pub fn hit(&self, position: Point<Pixels>) -> Option<DocPoint> {
        if let Some(b) = self.layouts.iter().find(|b| b.bounds.contains(&position)) {
            return Some(b.point(position));
        }
        let mut best: Option<(f32, &PlacedBlock)> = None;
        for b in &self.layouts {
            let (Some(top), Some(bottom)) = (b.top(), b.bottom()) else { continue };
            let distance = if position.y < top {
                f32::from(top - position.y)
            } else if position.y > bottom {
                f32::from(position.y - bottom)
            } else {
                0.0
            };
            if best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, b));
            }
        }
        best.map(|(_, b)| b.point(position))
    }

    pub fn begin(&mut self, point: DocPoint) {
        self.anchor = Some(point);
        self.range = Some(TextSelection::new(point, point));
        self.dragging = true;
    }

    pub fn select_word(&mut self, point: DocPoint) -> bool {
        let range = {
            let doc = self.doc.borrow();
            let Some(block) = doc.blocks.get(point.block) else {
                return false;
            };
            crate::selection::word_at(&block.text, point.offset)
        };
        if range.is_empty() {
            return false;
        }
        let anchor = DocPoint { block: point.block, offset: range.start };
        let focus = DocPoint { block: point.block, offset: range.end };
        self.anchor = Some(anchor);
        self.range = Some(TextSelection::new(anchor, focus));
        self.dragging = false;
        true
    }

    pub fn extend(&mut self, point: DocPoint) {
        if !self.dragging {
            return;
        }
        if let Some(anchor) = self.anchor {
            self.range = Some(TextSelection::new(anchor, point));
        }
    }

    /// The button came up: a click without a drag is not a selection.
    pub fn end(&mut self) {
        self.dragging = false;
        self.anchor = None;
        if self.range.is_some_and(|s| s.is_empty()) {
            self.range = None;
        }
    }

    pub fn clear(&mut self) {
        self.range = None;
        self.anchor = None;
        self.dragging = false;
    }

    /// Cmd-A: the whole conversation text.
    pub fn select_all(&mut self) -> bool {
        self.range = self.doc.borrow().all();
        self.anchor = self.range.map(|s| s.anchor);
        self.dragging = false;
        self.range.is_some()
    }

    pub fn text(&self) -> Option<String> {
        self.doc.borrow().selection_text(self.range?)
    }
}

/// Walks the rendered blocks in document order, handing out the next document block index.
pub struct BlockCursor {
    pub ui: SelectionHandle,
    pub next: usize,
}

impl BlockCursor {
    pub fn take(&mut self) -> usize {
        let n = self.next;
        self.next += 1;
        n
    }
}

pub fn leaf(cursor: &mut Option<&mut BlockCursor>, text: impl Into<SharedString>, font_size: f32, line_height: f32, inner: impl IntoElement) -> AnyElement {
    match cursor.as_deref_mut() {
        Some(c) => {
            let block = c.take();
            selectable(&c.ui, block, text, font_size, line_height, inner)
        }
        None => inner.into_any_element(),
    }
}

/// A wrapper that puts a selection overlay behind one rendered text block. The document
/// block index must match the one `selection::document` gives that text.
pub fn selectable(ui: &SelectionHandle, block: usize, text: impl Into<SharedString>, font_size: f32, line_height: f32, inner: impl IntoElement) -> AnyElement {
    placed(ui, block, text, font_size, line_height, None, None, true, inner)
}

pub fn selectable_line(ui: &SelectionHandle, block: usize, text: impl Into<SharedString>, font_size: f32, line_height: f32, family: Option<SharedString>, weight: Option<FontWeight>, inner: impl IntoElement) -> AnyElement {
    placed(ui, block, text, font_size, line_height, family, weight, false, inner)
}

pub fn selectable_wrapped(ui: &SelectionHandle, block: usize, text: impl Into<SharedString>, font_size: f32, line_height: f32, weight: Option<FontWeight>, inner: impl IntoElement) -> AnyElement {
    placed(ui, block, text, font_size, line_height, None, weight, true, inner)
}

fn placed(ui: &SelectionHandle, block: usize, text: impl Into<SharedString>, font_size: f32, line_height: f32, family: Option<SharedString>, weight: Option<FontWeight>, wraps: bool, inner: impl IntoElement) -> AnyElement {
    let text: SharedString = text.into();
    div()
        .relative()
        .min_w_0()
        .overflow_hidden()
        .child(
            div().absolute().top(px(0.)).left(px(0.)).size_full().child(SelectableOverlay {
                ui: ui.clone(),
                block,
                text,
                font_size: px(font_size),
                line_height: px(line_height),
                family,
                weight,
                wraps,
            }),
        )
        .child(inner)
        .into_any_element()
}

struct SelectableOverlay {
    ui: SelectionHandle,
    block: usize,
    text: SharedString,
    font_size: Pixels,
    line_height: Pixels,
    family: Option<SharedString>,
    weight: Option<FontWeight>,
    wraps: bool,
}

struct OverlayPrepaint {
    quads: Vec<PaintQuad>,
}

impl IntoElement for SelectableOverlay {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SelectableOverlay {
    type RequestLayoutState = ();
    type PrepaintState = OverlayPrepaint;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(format!("selection-block-{}", self.block).into()))
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut gpui::App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut gpui::App) -> OverlayPrepaint {
        let style = window.text_style();
        let mut face = style.font();
        if let Some(family) = self.family.clone() {
            face.family = family;
        }
        if let Some(weight) = self.weight {
            face.weight = weight;
        }
        let run = TextRun { len: self.text.len(), font: face, color: style.color, background_color: None, underline: None, strikethrough: None };
        let shaped: Vec<WrappedLine> = window
            .text_system()
            .shape_text(self.text.clone(), self.font_size, &[run], self.wraps.then_some(bounds.size.width), None)
            .map(|v| v.into_iter().collect())
            .unwrap_or_default();
        let mut lines = Vec::new();
        let mut start = 0usize;
        let mut y = px(0.);
        for line in shaped {
            let origin = point(bounds.left(), bounds.top() + y);
            let rows = line.wrap_boundaries().len() + 1;
            let len = line.len();
            lines.push(PlacedLine { line, origin, start });
            y += self.line_height * rows as f32;
            start += len + 1;
        }
        let range = {
            let ui = self.ui.borrow();
            ui.range.and_then(|sel| ui.doc.borrow().slice_for_block(self.block, sel))
        };
        let quads = range.map(|r| selection_quads(&lines, self.line_height, r)).unwrap_or_default();
        self.ui.borrow_mut().register(self.block, self.text.clone(), bounds, self.line_height, lines);
        OverlayPrepaint { quads }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), prepaint: &mut OverlayPrepaint, window: &mut Window, _: &mut gpui::App) {
        for quad in prepaint.quads.drain(..) {
            window.paint_quad(quad);
        }
    }
}

fn selection_quads(lines: &[PlacedLine], lh: Pixels, range: std::ops::Range<usize>) -> Vec<PaintQuad> {
    let mut quads = Vec::new();
    for placed in lines {
        let line_start = placed.start;
        let line_end = line_start + placed.line.len();
        if range.end < line_start || range.start > line_end {
            continue;
        }
        let a = placed.line.position_for_index(range.start.saturating_sub(line_start).min(placed.line.len()), lh).unwrap_or(point(px(0.), px(0.)));
        let b = placed.line.position_for_index((range.end - line_start).min(placed.line.len()), lh).unwrap_or(point(px(0.), px(0.)));
        let row_a = (a.y / lh).floor() as i32;
        let row_b = (b.y / lh).floor() as i32;
        for r in row_a..=row_b {
            let x0 = if r == row_a { a.x } else { px(0.) };
            let x1 = if r == row_b { b.x } else { px(10_000.) };
            quads.push(fill(
                Bounds::from_corners(
                    point(placed.origin.x + x0, placed.origin.y + lh * r as f32),
                    point(placed.origin.x + x1.max(x0), placed.origin.y + lh * (r as f32 + 1.)),
                ),
                gpui::blue().opacity(0.25),
            ));
        }
    }
    quads
}
