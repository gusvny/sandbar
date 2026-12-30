//! What a frame painted, kept for the real-event tests: every piece of text with the bounds
//! it was painted at, in paint order. The frame is the only source; nothing here reads state
//! or guesses. A frame lays out and paints the whole column it is given, so text scrolled or
//! clipped out of view is still reported, at bounds outside the box that holds it: a test
//! compares those bounds with that box (`know-body`, `task-body`) to tell what is on screen.
//!
//! Off by default: a test turns recording on for exactly one draw, then takes the list.
//! `wrap` sits between a text element and its parent and changes nothing about layout or
//! painting; it only reports the text and its bounds when a test is recording.
//!
//! A mark is the same for something that paints no text (a shade over a table's edge): the
//! view names it where it paints it, and a test asks whether the frame drew it by name —
//! unlike GPUI's debug selectors, which the frame never forgets.

use std::cell::{Cell, RefCell};

use gpui::{App, Bounds, Element, ElementId, FontWeight, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels, SharedString, Window};

/// Something a test asks for by name, and where it was painted: a view draws it from a
/// canvas and names it, so a test can tell whether the frame drew it.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub name: SharedString,
    pub bounds: Bounds<Pixels>,
    pub colour: Option<Hsla>,
}

/// One piece of text and the window-space bounds it was painted in, with the text colour
/// when the element named one (a folder tinted by a change, say), and the face and weight
/// of the text style it was painted in (a bold header row, a cell in monospace).
#[derive(Clone, Debug, PartialEq)]
pub struct PaintedText {
    pub text: SharedString,
    pub bounds: Bounds<Pixels>,
    pub colour: Option<Hsla>,
    pub weight: FontWeight,
    pub family: SharedString,
}

thread_local! {
    static RECORDING: Cell<bool> = const { Cell::new(false) };
    static PAINTED: RefCell<Vec<PaintedText>> = const { RefCell::new(Vec::new()) };
    static MARKS: RefCell<Vec<Mark>> = const { RefCell::new(Vec::new()) };
}

/// Start a fresh recording: the next draws append to an empty list.
pub fn begin() {
    PAINTED.with(|p| p.borrow_mut().clear());
    MARKS.with(|m| m.borrow_mut().clear());
    RECORDING.with(|r| r.set(true));
}

/// The marks the last recording drew, in paint order.
pub fn take_marks() -> Vec<Mark> {
    MARKS.with(|m| std::mem::take(&mut *m.borrow_mut()))
}

/// Stop recording and take everything painted since `begin`.
pub fn end() -> Vec<PaintedText> {
    RECORDING.with(|r| r.set(false));
    PAINTED.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Whether a test is recording (the harness is; the window never is).
pub fn is_recording() -> bool {
    RECORDING.with(|r| r.get())
}

/// Report one piece of text painted at `bounds` in `colour` (when the element names one),
/// in no particular text style. A no-op unless a test is recording.
pub fn push(text: impl Into<SharedString>, bounds: Bounds<Pixels>, colour: Option<Hsla>) {
    push_styled(text, bounds, colour, FontWeight::NORMAL, SharedString::default());
}

/// As `push`, with the weight and face the text was painted in.
pub fn push_styled(text: impl Into<SharedString>, bounds: Bounds<Pixels>, colour: Option<Hsla>, weight: FontWeight, family: SharedString) {
    if !is_recording() {
        return;
    }
    let text = text.into();
    if text.trim().is_empty() {
        return;
    }
    PAINTED.with(|p| p.borrow_mut().push(PaintedText { text, bounds, colour, weight, family }));
}

/// Report that the thing named `name` was painted at `bounds` (a shade over a table's
/// edge, drawn from a canvas's paint). A no-op unless a test is recording.
pub fn mark(name: impl Into<SharedString>, bounds: Bounds<Pixels>) {
    mark_coloured(name, bounds, None);
}

pub fn mark_coloured(name: impl Into<SharedString>, bounds: Bounds<Pixels>, colour: Option<Hsla>) {
    if is_recording() {
        MARKS.with(|m| m.borrow_mut().push(Mark { name: name.into(), bounds, colour }));
    }
}

/// A text element that reports itself as it paints. Its layout, id and painting are the
/// inner element's, unchanged.
pub struct Recorded<E> {
    text: SharedString,
    colour: Option<Hsla>,
    inner: E,
}

/// Wrap a text element so a test can read what the frame drew. `text` is what is shown
/// (runs flattened, a code block's lines, a field's content).
pub fn wrap<E: Element>(text: impl Into<SharedString>, inner: E) -> Recorded<E> {
    Recorded { text: text.into(), colour: None, inner }
}

/// As `wrap`, with the colour the text was drawn in, for a test that must tell a tinted
/// piece of text from a plain one.
pub fn wrap_coloured<E: Element>(text: impl Into<SharedString>, colour: Hsla, inner: E) -> Recorded<E> {
    Recorded { text: text.into(), colour: Some(colour), inner }
}

impl<E: Element> Element for Recorded<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = E::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.inner.id()
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        self.inner.source_location()
    }

    fn request_layout(&mut self, id: Option<&GlobalElementId>, inspector_id: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, Self::RequestLayoutState) {
        self.inner.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(&mut self, id: Option<&GlobalElementId>, inspector_id: Option<&InspectorElementId>, bounds: Bounds<Pixels>, request_layout: &mut Self::RequestLayoutState, window: &mut Window, cx: &mut App) -> Self::PrepaintState {
        self.inner.prepaint(id, inspector_id, bounds, request_layout, window, cx)
    }

    fn paint(&mut self, id: Option<&GlobalElementId>, inspector_id: Option<&InspectorElementId>, bounds: Bounds<Pixels>, request_layout: &mut Self::RequestLayoutState, prepaint: &mut Self::PrepaintState, window: &mut Window, cx: &mut App) {
        // The text style in force here is the one the inner element paints with.
        let style = window.text_style();
        push_styled(self.text.clone(), bounds, self.colour, style.font_weight, style.font_family.clone());
        self.inner.paint(id, inspector_id, bounds, request_layout, prepaint, window, cx)
    }
}

impl<E: Element> IntoElement for Recorded<E> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}
