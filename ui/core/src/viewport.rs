//! The transcript's window: where each row sits, which rows a frame builds, and what the
//! list's height is, from the heights the last frames measured (261204-iS1F).
//!
//! The transcript used to lay out every row of every message on every frame: with the host's
//! 83-message, 1718-entry session the frame time grew with the conversation until a keystroke
//! was dead. A frame now builds only the rows that intersect the viewport plus one screen
//! beyond it, at their measured positions; the rest of the list's height is kept as
//! arithmetic, so the scrollbar, the scroll position and "jump to the newest" behave as if
//! every row were there.
//!
//! A row's height is not known until a frame has laid it out. Until then it is the average of
//! what has been measured (or a sensible default), which keeps the window's arithmetic exact
//! for the rows that are on screen and approximate for the ones that are not — and a row is
//! measured the moment it is built, so the approximation is corrected as the reader reaches
//! it. Pure functions and a small struct: no window, no GPU, tested by `verify.sh`.

/// The vertical air between two rows (the chat column's gap).
pub const ROW_GAP: f32 = 20.;

/// The height a row is given before any row has been measured.
pub const DEFAULT_HEIGHT: f32 = 120.;

/// How far beyond the viewport, in screens, a frame builds rows: one screen, both ways.
pub const OVERSCAN_SCREENS: f32 = 1.0;

/// The shortest and longest a row may be believed to be: a measurement outside them is a
/// layout accident, not a message, and would make the scroll extent nonsense.
const MIN_HEIGHT: f32 = 8.;
const MAX_HEIGHT: f32 = 20_000.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemKey {
    Row(i64),
    Gap(i64),
    Live(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowEdit {
    pub at: usize,
    pub removed: usize,
    pub added: usize,
}

pub fn item_edits(old: &[ItemKey], new: &[ItemKey]) -> Vec<RowEdit> {
    let mut at: std::collections::BTreeMap<ItemKey, usize> = std::collections::BTreeMap::new();
    for (i, key) in old.iter().enumerate() {
        at.entry(*key).or_insert(i);
    }
    let mut edits = Vec::new();
    let mut i = 0usize;
    let mut run = 0usize;
    for key in new {
        match at.get(key).copied() {
            Some(p) if p >= i => {
                if p > i || run > 0 {
                    edits.push(RowEdit { at: i, removed: p - i, added: run });
                }
                i = p + 1;
                run = 0;
            }
            _ => run += 1,
        }
    }
    if i < old.len() || run > 0 {
        edits.push(RowEdit { at: i, removed: old.len() - i, added: run });
    }
    edits
}

pub fn remap_row(row: usize, edits: &[RowEdit]) -> Option<usize> {
    let mut delta = 0isize;
    for edit in edits {
        if row < edit.at {
            break;
        }
        if row < edit.at + edit.removed {
            return None;
        }
        delta += edit.added as isize - edit.removed as isize;
    }
    Some((row as isize + delta).max(0) as usize)
}

pub fn remap_block(block: crate::copy::Block, edits: &[RowEdit]) -> Option<crate::copy::Block> {
    use crate::copy::Block;
    match block {
        Block::User(i) => remap_row(i, edits).map(Block::User),
        Block::Assistant(i) => remap_row(i, edits).map(Block::Assistant),
        Block::Tool { msg, tool, part } => remap_row(msg, edits).map(|msg| Block::Tool { msg, tool, part }),
    }
}

pub fn nearest_row(row: usize, edits: &[RowEdit]) -> usize {
    let mut row = row;
    let mut delta = 0isize;
    for edit in edits {
        if row < edit.at {
            break;
        }
        if row < edit.at + edit.removed {
            row = edit.at + edit.removed;
        }
        delta += edit.added as isize - edit.removed as isize;
    }
    (row as isize + delta).max(0) as usize
}

/// The heights of a transcript's rows, as the frames measured them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Heights {
    measured: Vec<Option<f32>>,
    carried: Vec<Option<f32>>,
    /// The width the rows were measured at: a resize re-wraps the text, so the heights are
    /// measured again (they are never carried across a width).
    width: f32,
    sum: f32,
    count: usize,
}

impl Heights {
    /// Take the transcript's shape for this frame: `rows` rows, laid out at `width`. New rows
    /// are unmeasured; a different width forgets every height (the text wraps differently).
    pub fn prepare(&mut self, rows: usize, width: f32) {
        if (width - self.width).abs() >= 0.5 && self.width > 0. {
            self.measured.clear();
            self.carried.clear();
            self.sum = 0.;
            self.count = 0;
        }
        self.width = width;
        if self.measured.len() != rows {
            self.measured.resize(rows, None);
            self.carried.resize(rows, None);
            self.sum = self.measured.iter().flatten().sum();
            self.count = self.measured.iter().flatten().count();
        }
    }

    /// How many rows the transcript has.
    pub fn len(&self) -> usize {
        self.measured.len()
    }

    pub fn prepend(&mut self, rows: usize) {
        if rows == 0 {
            return;
        }
        self.measured.splice(0..0, std::iter::repeat(None).take(rows));
        self.carried.splice(0..0, std::iter::repeat(None).take(rows));
    }

    pub fn apply(&mut self, edits: &[RowEdit]) {
        self.carried.resize(self.measured.len(), None);
        let mut delta = 0isize;
        for edit in edits {
            let start = ((edit.at as isize + delta).max(0) as usize).min(self.measured.len());
            let end = (start + edit.removed).min(self.measured.len());
            let carried = if edit.removed == 0 || edit.added == 0 {
                vec![None; edit.added]
            } else if edit.removed == 1 && edit.added == 1 {
                vec![self.measured.get(start).copied().flatten()]
            } else {
                let known: Vec<f32> = self.measured[start..end].iter().flatten().copied().collect();
                if known.is_empty() {
                    vec![None; edit.added]
                } else {
                    let share = (known.iter().sum::<f32>() / edit.added as f32).max(MIN_HEIGHT);
                    vec![Some(share); edit.added]
                }
            };
            self.measured.splice(start..end, std::iter::repeat(None).take(edit.added));
            self.carried.splice(start..end, carried);
            delta += edit.added as isize - edit.removed as isize;
        }
        self.sum = self.measured.iter().flatten().sum();
        self.count = self.measured.iter().flatten().count();
    }

    pub fn is_empty(&self) -> bool {
        self.measured.is_empty()
    }

    /// The height a frame measured for row `i`, if one has.
    pub fn measured(&self, i: usize) -> Option<f32> {
        self.measured.get(i).copied().flatten()
    }

    pub fn shrank_since(&self, before: &Heights) -> bool {
        (0..self.len()).any(|i| match (before.measured(i), self.measured(i)) {
            (Some(a), Some(b)) => b < a - 0.5,
            _ => false,
        })
    }

    /// The height an unmeasured row is given: the average of what has been measured, or the
    /// default before anything has.
    pub fn estimate(&self) -> f32 {
        if self.count == 0 {
            DEFAULT_HEIGHT
        } else {
            (self.sum / self.count as f32).round().clamp(MIN_HEIGHT, MAX_HEIGHT)
        }
    }

    /// The height row `i` is placed at.
    pub fn height(&self, i: usize) -> f32 {
        self.measured(i).or_else(|| self.carried.get(i).copied().flatten()).unwrap_or_else(|| self.estimate())
    }

    /// Record what a frame measured for row `i`; whether it moved (by at least half a pixel,
    /// or from nothing), so the caller knows a frame must be drawn to place the rows below
    /// it and grow the list. A measurement that repeats changes nothing.
    pub fn set(&mut self, i: usize, height: f32) -> bool {
        let height = height.round().clamp(MIN_HEIGHT, MAX_HEIGHT);
        if self.measured.get(i).copied().flatten().is_none_or(|before| (before - height).abs() >= 0.5) {
            while self.measured.len() <= i {
                self.measured.push(None);
            }
            if let Some(before) = self.measured[i] {
                self.sum -= before;
                self.count -= 1;
            }
            self.measured[i] = Some(height);
            if let Some(slot) = self.carried.get_mut(i) {
                *slot = None;
            }
            self.sum += height;
            self.count += 1;
            true
        } else {
            false
        }
    }

    pub fn row_at(&self, offset: f32) -> usize {
        let mut at = 0.;
        for i in 0..self.measured.len() {
            if at + self.height(i) > offset {
                return i;
            }
            at += self.height(i) + ROW_GAP;
        }
        self.measured.len()
    }

    /// The distance from the top of the list to the top of row `i`.
    pub fn offset(&self, i: usize) -> f32 {
        let mut at = 0.;
        for k in 0..i.min(self.measured.len()) {
            at += self.height(k) + ROW_GAP;
        }
        at
    }

    /// The offset of every row before `upto`, in one pass (a frame places the window's rows
    /// from this, so placing them costs one pass over the list, not one per row).
    pub fn offsets(&self, upto: usize) -> Vec<f32> {
        let upto = upto.min(self.measured.len());
        let mut out = Vec::with_capacity(upto);
        let mut at = 0.;
        for i in 0..upto {
            out.push(at);
            at += self.height(i) + ROW_GAP;
        }
        out
    }

    /// The whole list's height, gaps included (and no trailing gap).
    pub fn total(&self) -> f32 {
        if self.measured.is_empty() {
            return 0.;
        }
        (0..self.measured.len()).map(|i| self.height(i)).sum::<f32>() + ROW_GAP * (self.measured.len() - 1) as f32
    }
}

/// Where a reader is in the list, independent of the rows above it: the row at the top of
/// the viewport and how far into that row the viewport starts (negative in the gap above a
/// row). An anchor belongs to the height table the reader last saw — the one the last drawn
/// frame placed its rows by, not the one that frame's own measurements left behind, since
/// those moved the rows under the reader without a frame showing it; correcting the anchor
/// against the current table keeps the reader's row and place in it still.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub row: usize,
    pub into: f32,
}

impl Anchor {
    /// Capture the row at `scroll_top`, in the coordinates of the table the reader is looking
    /// at: the one the last frame placed its rows by, taken before that frame's measurements.
    /// A capture made from the table after them already reads the reader in a different row,
    /// and the correction can no longer see the move. There is nothing to anchor while
    /// following (that mode belongs to the newest message), or before the list has any rows.
    pub fn capture(heights: &Heights, scroll_top: f32, following: bool) -> Option<Self> {
        if following || heights.is_empty() {
            return None;
        }
        let scroll_top = scroll_top.max(0.);
        let tops = heights.offsets(heights.len());
        // A viewport in the gap after a row belongs to the next row, with a negative
        // `into`. Then a change to the row before it is a change above the anchor and is
        // corrected, while a change to the anchor's own height leaves its top where it was.
        let row = tops.iter().enumerate()
            .find(|(i, top)| *top + heights.height(*i) > scroll_top)
            .map(|(i, _)| i)
            .unwrap_or(heights.len() - 1);
        Some(Self { row, into: scroll_top - tops[row] })
    }

    pub fn after_prepend(&self, rows: usize) -> Self {
        Self { row: self.row + rows, into: self.into }
    }

    pub fn after_edits(&self, edits: &[RowEdit]) -> Self {
        Self { row: nearest_row(self.row, edits), into: self.into }
    }

    /// The corrected scroll offset from the anchor row's tops in the previous and current
    /// frames. Only the difference moves the reader; `into` is preserved exactly. When rows
    /// were inserted or removed above, pass the same row's new top as `current_top`.
    pub fn correct(&self, previous_top: f32, current_top: f32) -> f32 {
        previous_top + self.into + (current_top - previous_top)
    }

    /// Correct against two height tables: the one the anchor was captured in and the current
    /// one. The transcript appends rows, so the anchor keeps its index; if it no longer exists,
    /// the nearest surviving row (the last) takes its place.
    pub fn correct_in(&self, previous: &Heights, current: &Heights) -> f32 {
        if current.is_empty() {
            return 0.;
        }
        let row = self.row.min(current.len().saturating_sub(1));
        self.correct(previous.offset(self.row), current.offset(row))
    }
}

/// The rows a frame builds: `start..end`, and the list's whole height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub start: usize,
    pub end: usize,
    pub total: f32,
}

pub const FIRST_ROWS: usize = 6;

/// The rows that intersect the viewport (which starts `scroll_top` down the list and is
/// `viewport` tall) plus `overscan_screens` screens beyond each end.
pub fn window(heights: &Heights, scroll_top: f32, viewport: f32, overscan_screens: f32) -> Window {
    let n = heights.len();
    let total = heights.total();
    if n == 0 {
        return Window { start: 0, end: 0, total };
    }
    if !(viewport > 0.) {
        let end = (heights.row_at(scroll_top) + FIRST_ROWS).min(n);
        return Window { start: end.saturating_sub(FIRST_ROWS), end, total };
    }
    let scroll_top = if scroll_top.is_finite() { scroll_top.clamp(0., (total - viewport).max(0.)) } else { 0. };
    let margin = viewport * overscan_screens.max(0.);
    let top = (scroll_top - margin).max(0.);
    let bottom = scroll_top + viewport + margin;
    let mut start = 0;
    let mut at = 0.;
    while start < n {
        let h = heights.height(start);
        if at + h + ROW_GAP > top {
            break;
        }
        at += h + ROW_GAP;
        start += 1;
    }
    let mut end = start;
    let mut at = heights.offset(start);
    while end < n {
        if at > bottom {
            break;
        }
        at += heights.height(end) + ROW_GAP;
        end += 1;
    }
    Window { start, end: end.min(n), total }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(heights: &[f32]) -> Heights {
        let mut h = Heights::default();
        h.prepare(heights.len(), 900.);
        for (i, height) in heights.iter().enumerate() {
            h.set(i, *height);
        }
        h
    }

    #[test]
    fn the_window_is_the_rows_in_view_plus_one_screen_each_way() {
        // Forty rows of 100 px, a 20 px gap: 4000 + 780 = 4780 px of list.
        let h = measured(&[100.; 40]);
        let total = h.total();
        assert_eq!(total, 100. * 40. + 20. * 39.);
        // A 600 px viewport at the top: one screen (600) of margin below, none above.
        let w = window(&h, 0., 600., OVERSCAN_SCREENS);
        assert_eq!(w.start, 0);
        assert!(w.end >= 5, "at least the rows in view: {w:?}");
        assert!(w.end < 40, "…and not the whole transcript: {w:?}");
        assert_eq!(w.total, total);

        // The middle of the list: a screen above and below.
        let mid = window(&h, 2000., 600., OVERSCAN_SCREENS);
        assert!(mid.start > 0 && mid.end < 40, "{mid:?}");
        let above = 2000. - 600.;
        assert!(h.offset(mid.start) <= above + 120., "the first built row is on the margin's edge: {}", h.offset(mid.start));
        assert!(h.offset(mid.end - 1) >= 2000. + 600. - 120., "the last is past the viewport's foot");

        // The bottom: the last rows are built and nothing after them exists.
        let bottom = window(&h, total - 600., 600., OVERSCAN_SCREENS);
        assert_eq!(bottom.end, 40);
        assert!(bottom.start < 40);
    }

    #[test]
    fn a_tick_builds_a_handful_of_rows_however_long_the_transcript_is() {
        let h = measured(&[100.; 1500]);
        let w = window(&h, 100_000., 900., OVERSCAN_SCREENS);
        assert!(w.end - w.start <= 28, "three screens of 100 px rows and gaps: {} rows", w.end - w.start);
        assert!(w.end - w.start >= 6, "at least the rows on screen: {}", w.end - w.start);
    }

    #[test]
    fn an_unmeasured_row_is_placed_at_the_average_and_a_later_measurement_moves_it() {
        let mut h = Heights::default();
        h.prepare(3, 900.);
        assert_eq!(h.estimate(), DEFAULT_HEIGHT, "nothing measured yet: the default");
        assert_eq!(h.total(), DEFAULT_HEIGHT * 3. + ROW_GAP * 2.);
        assert!(h.set(0, 40.), "the first measurement is a change");
        assert_eq!(h.estimate(), 40., "the measured row is the average");
        assert_eq!(h.height(1), 40., "the other rows follow it");
        assert!(!h.set(0, 40.2), "a measurement that repeats (within half a pixel) is no change");
        assert!(h.set(0, 42.), "a real move is");
        assert_eq!(h.offset(2), 42. + ROW_GAP + 42. + ROW_GAP, "an unmeasured row takes the average (42 now), not the height measured before it");
    }

    #[test]
    fn a_half_pixel_measurement_is_kept_whole_so_the_table_and_the_list_agree() {
        let mut h = Heights::default();
        h.prepare(3, 900.);
        assert!(h.set(1, 426.5), "the first measurement is a change");
        assert_eq!(h.measured(1), Some(427.), "the table keeps whole pixels: the layout engine rounds a box against the position it is laid out at, so the same row measures 426.5 from one place and 427 from another");
        assert!(!h.set(1, 427.), "measured again from the other position, the row is the same height: nothing is re-derived");
        assert_eq!(h.offset(2), 427. + ROW_GAP + 427. + ROW_GAP, "and every row after it, measured or at the estimate, is placed at a whole pixel");
        assert_eq!(h.estimate(), 427., "the estimate the unbuilt rows are placed at is whole too");
        h.set(0, 68.);
        assert_eq!(h.estimate(), 248., "the average of two whole heights that falls on a half is kept whole: every row, measured or estimated, is placed at a whole pixel, so where it is laid out never changes what it measures");
        assert!(h.set(1, 425.4), "a real move of a pixel is a change");
        assert_eq!(h.measured(1), Some(425.));
        let mut narrow = Heights::default();
        narrow.prepare(1, 900.);
        assert!(narrow.set(0, 0.2), "a row shorter than the minimum is raised to it");
        assert_eq!(narrow.measured(0), Some(MIN_HEIGHT));
    }

    #[test]
    fn a_row_remeasured_shorter_is_a_shrink_and_a_first_measurement_is_not() {
        let before = measured(&[100., 200., 300.]);
        let mut shorter = before.clone();
        shorter.set(1, 150.);
        assert!(shorter.shrank_since(&before), "the row the reader saw changed height: a shrink");
        assert!(!before.shrank_since(&shorter), "a row measured taller is no shrink");
        assert!(!before.shrank_since(&before), "a table is no shrink of itself");
        let mut first = Heights::default();
        first.prepare(2, 900.);
        first.set(0, 100.);
        let mut then = first.clone();
        then.set(1, 40.);
        assert!(!then.shrank_since(&first), "a row measured for the first time is the list learning it, not the content shrinking");
        let mut narrower = before.clone();
        narrower.prepare(3, 700.);
        assert!(!narrower.shrank_since(&before), "a resize forgets the heights; it is no shrink");
    }

    #[test]
    fn a_resize_forgets_every_height_because_the_text_wraps_differently() {
        let mut h = measured(&[100., 200., 300.]);
        assert!(h.measured(2).is_some());
        h.prepare(3, 700.);
        assert_eq!(h.measured(2), None, "another width: the rows are measured again");
        assert_eq!(h.total(), DEFAULT_HEIGHT * 3. + ROW_GAP * 2.);
        h.set(0, 90.);
        h.prepare(3, 700.);
        assert_eq!(h.measured(0), Some(90.), "the same width keeps what was measured");
        h.prepare(4, 700.);
        assert_eq!((h.len(), h.measured(3)), (4, None), "a new message is unmeasured");
    }

    #[test]
    fn an_anchor_is_read_through_the_table_the_reader_saw_not_the_one_its_frame_left() {
        // The frame placed row 2 at 340 and the reader sits 35 px into it; only then did the
        // frame measure row 0, which it built in the margin above, at 300 instead of 100.
        let seen = measured(&[100., 200., 300.]);
        let mut after = seen.clone();
        after.set(0, 300.);
        // Read before that measurement and corrected after it: the reader's row and place survive.
        let anchor = Anchor::capture(&seen, 375., false).unwrap();
        assert_eq!(anchor, Anchor { row: 2, into: 35. });
        let corrected = anchor.correct_in(&seen, &after);
        assert_eq!(corrected, 575.);
        assert_eq!(corrected - after.offset(2), 35., "the anchor row keeps the reader's place");
        // Read after it, the reader is already in another row, and the correction is the
        // identity: the row they had moves under them. The caller passes the table the last
        // frame placed its rows by, not the one it left.
        let late = Anchor::capture(&after, 375., false).unwrap();
        assert_eq!(late, Anchor { row: 1, into: 55. });
        assert_eq!(late.correct_in(&after, &after), 375.);
        assert_eq!(375. - after.offset(2), -165., "the row the reader had is now 165 px above the viewport");
    }

    #[test]
    fn an_anchor_moves_by_a_row_measured_taller_or_shorter_above_it() {
        for (above, expected) in [(160., 435.), (40., 315.)] {
            let before = measured(&[100., 200., 300., 400.]);
            let anchor = Anchor::capture(&before, 375., false).unwrap();
            assert_eq!(anchor, Anchor { row: 2, into: 35. });
            let mut after = before.clone();
            after.set(0, above);
            let corrected = anchor.correct_in(&before, &after);
            assert_eq!(corrected, expected, "the offset moves by exactly the row above's delta");
            assert_eq!(corrected - after.offset(2), 35., "the anchor row keeps the reader's place");
        }
    }

    #[test]
    fn an_anchor_moves_when_an_estimate_above_is_first_measured() {
        let mut before = Heights::default();
        before.prepare(3, 900.);
        before.set(1, 200.);
        before.set(2, 300.);
        let anchor = Anchor::capture(&before, 525., false).unwrap();
        assert_eq!(anchor, Anchor { row: 2, into: 35. });
        let mut after = before.clone();
        after.set(0, 100.);
        assert_eq!(anchor.correct_in(&before, &after), 375.);
    }

    #[test]
    fn a_row_added_or_removed_above_moves_the_anchor_by_its_whole_height() {
        // The caller maps the same row to its new index; `correct` takes that row's two tops.
        let before = measured(&[100., 200., 300.]);
        let anchor = Anchor::capture(&before, 375., false).unwrap();
        let added = measured(&[50., 100., 200., 300.]);
        assert_eq!(anchor.correct(before.offset(2), added.offset(3)), 445.);

        let before = measured(&[50., 100., 200., 300.]);
        let anchor = Anchor::capture(&before, 435., false).unwrap();
        let removed = measured(&[100., 200., 300.]);
        assert_eq!(anchor.correct(before.offset(3), removed.offset(2)), 365.);
    }

    #[test]
    fn a_page_inserted_above_keeps_the_reader_row_and_place() {
        let before = measured(&[100., 200., 300.]);
        let anchor = Anchor::capture(&before, 375., false).unwrap();
        assert_eq!(anchor, Anchor { row: 2, into: 35. });
        let mut after = before.clone();
        after.prepend(2);
        assert_eq!(after.len(), 5);
        assert_eq!(after.measured(0), None);
        assert_eq!(after.measured(1), None);
        assert_eq!(after.measured(2), Some(100.));
        assert_eq!(after.measured(4), Some(300.));
        let shifted = anchor.after_prepend(2);
        assert_eq!(shifted, Anchor { row: 4, into: 35. });
        assert!(after.offset(4) > before.offset(2), "the old top moved down by the inserted page");
        let mut previous = before.clone();
        previous.prepend(2);
        let corrected = shifted.correct_in(&previous, &after);
        assert_eq!(corrected, after.offset(4) + 35.);
        assert_eq!(corrected - after.offset(4), 35., "the old top row keeps the reader's place");
    }

    #[test]
    fn a_resize_that_forgets_the_heights_keeps_the_anchor() {
        let before = measured(&[100., 200., 300.]);
        let anchor = Anchor::capture(&before, 375., false).unwrap();
        let mut after = before.clone();
        after.prepare(3, 700.);
        assert_eq!(after.measured(2), None);
        let corrected = anchor.correct_in(&before, &after);
        assert_eq!(corrected, 315.);
        assert_eq!(corrected - after.offset(2), 35.);
    }

    #[test]
    fn rows_below_an_anchor_move_nothing_and_a_vanishing_anchor_keeps_the_last_row() {
        let before = measured(&[100., 200., 300., 400.]);
        let anchor = Anchor::capture(&before, 375., false).unwrap();
        let mut after = before.clone();
        after.set(3, 900.);
        assert_eq!(anchor.correct_in(&before, &after), 375.);

        let after = measured(&[100., 250.]);
        let corrected = anchor.correct_in(&before, &after);
        assert_eq!(corrected, 155.);
        assert_eq!(corrected - after.offset(1), 35.);
    }

    #[test]
    fn a_gap_anchors_the_next_row_and_following_anchors_nothing() {
        let h = measured(&[100., 200., 300.]);
        assert_eq!(Anchor::capture(&h, 110., false), Some(Anchor { row: 1, into: -10. }));
        assert_eq!(Anchor::capture(&h, 375., true), None, "following belongs to the newest message, not an anchor");
    }

    #[test]
    fn the_newest_rows_are_built_at_the_end_and_the_top_at_the_top() {
        let mut h = Heights::default();
        h.prepare(4, 900.);
        for i in 0..4 {
            h.set(i, 50.);
        }
        // The list is 260 px tall in a 100 px viewport: at the end (160) the last two rows.
        let w = window(&h, h.total() - 100., 100., 0.);
        assert_eq!(w.end, 4);
        assert!(w.start >= 1, "{w:?}");
        let top = window(&h, 0., 100., 0.);
        assert_eq!(top.start, 0);
        assert!(top.end >= 1);
    }

    #[test]
    fn the_edits_between_two_lists_keep_every_row_that_stays_where_it_is() {
        use ItemKey::{Gap, Live, Row};
        let old = [Row(1), Row(2), Row(3), Live(0)];
        assert_eq!(item_edits(&old, &old), vec![], "nothing changed");
        assert_eq!(item_edits(&old, &[Row(0), Row(1), Row(2), Row(3), Live(0)]), vec![RowEdit { at: 0, removed: 0, added: 1 }], "a page went in above");
        assert_eq!(item_edits(&old, &[Row(1), Row(2), Gap(3), Row(3), Row(4), Live(0)]), vec![RowEdit { at: 2, removed: 0, added: 1 }, RowEdit { at: 3, removed: 0, added: 1 }], "the marker of the rows not loaded and the row that arrived went in below the held run");
        assert_eq!(item_edits(&old, &[Row(1), Row(2), Row(3), Row(4), Live(0)]), vec![RowEdit { at: 3, removed: 0, added: 1 }], "a message arrived at the foot");
        assert_eq!(item_edits(&old, &[Row(2), Row(3), Live(0)]), vec![RowEdit { at: 0, removed: 1, added: 0 }], "the oldest row was set aside");
        assert_eq!(item_edits(&old, &[]), vec![RowEdit { at: 0, removed: 4, added: 0 }], "another transcript is on screen");

        let edits = item_edits(&old, &[Row(0), Row(1), Row(2), Row(3), Live(0)]);
        assert_eq!(remap_row(0, &edits), Some(1));
        assert_eq!(remap_row(3, &edits), Some(4));
        let gone = item_edits(&old, &[Row(1), Live(0)]);
        assert_eq!(remap_row(1, &gone), None, "the row is gone");
        assert_eq!(nearest_row(1, &gone), 1, "the reader's row is gone: the first row that stood after it takes its place");
    }

    #[test]
    fn rows_inserted_anywhere_keep_the_row_the_reader_looks_at() {
        let before = measured(&[100., 200., 300.]);
        let anchor = Anchor::capture(&before, 375., false).unwrap();
        assert_eq!(anchor, Anchor { row: 2, into: 35. });
        let edits = [RowEdit { at: 1, removed: 0, added: 2 }];
        let mut after = before.clone();
        after.apply(&edits);
        assert_eq!(after.len(), 5);
        assert_eq!(after.measured(0), Some(100.));
        assert_eq!(after.measured(1), None);
        assert_eq!(after.measured(2), None);
        assert_eq!(after.measured(3), Some(200.));
        assert_eq!(after.measured(4), Some(300.));
        let kept = anchor.after_edits(&edits);
        assert_eq!(kept, Anchor { row: 4, into: 35. });
        let mut previous = before.clone();
        previous.apply(&edits);
        let corrected = kept.correct_in(&previous, &after);
        assert_eq!(corrected, after.offset(4) + 35.);

        let below = Anchor::capture(&before, 0., false).unwrap();
        assert_eq!(below.after_edits(&edits), Anchor { row: 0, into: 0. }, "a reader above the rows that arrived does not move");
    }

    #[test]
    fn a_live_row_swapped_for_its_snapshot_keeps_its_measured_height() {
        use ItemKey::{Live, Row};
        let edits = item_edits(&[Row(10), Live(0)], &[Row(10), Row(336)]);
        assert_eq!(edits, vec![RowEdit { at: 1, removed: 1, added: 1 }]);
        let mut h = measured(&[60., 3_000.]);
        let total = h.total();
        h.apply(&edits);
        assert_eq!(h.height(1), 3_000., "a 1-for-1 swap carries the measured height, not the tiny average");
        assert_eq!(h.measured(1), None, "the slot is still re-measured by the next paint");
        assert!((h.total() - total).abs() < 0.01);
        h.prepare(2, 900.);
        assert!(h.set(1, 3_000.), "the next paint records the real measurement of the new slot");
        assert!(!h.set(1, 3_000.), "re-measuring the same height changes nothing");
        assert!((h.total() - total).abs() < 0.01);

        let swap = item_edits(&[Row(10), Row(336)], &[Row(10), Live(0)]);
        h.apply(&swap);
        assert!((h.total() - total).abs() < 0.01);
    }

    #[test]
    fn a_tall_live_row_split_into_server_rows_keeps_its_total_height_until_remeasured() {
        use ItemKey::{Live, Row};
        let edits = item_edits(&[Row(10), Live(0)], &[Row(10), Row(336), Row(337)]);
        assert_eq!(edits, vec![RowEdit { at: 1, removed: 1, added: 2 }]);
        let mut h = measured(&[60., 3_000.]);
        let total = h.total();
        h.apply(&edits);
        assert_eq!((h.height(1), h.height(2)), (1_500., 1_500.));
        assert!((h.total() - (total + ROW_GAP)).abs() < 0.01, "sum of carried heights is kept; only the extra row gap is new");
        h.prepare(3, 900.);
        h.set(1, 1_800.);
        h.set(2, 1_200.);
        assert!((h.total() - (total + ROW_GAP)).abs() < 0.01, "once re-measured to the same real heights the total is continuous");

        let merge = item_edits(&[Row(10), Row(336), Row(337)], &[Row(10), Live(0)]);
        let mut merged = h.clone();
        merged.apply(&merge);
        assert!((merged.total() - total).abs() < 0.01, "merging back sums the measured parts into the one row");
    }

    #[test]
    fn a_streaming_bottom_row_and_a_shorter_upper_row_keep_the_anchor_and_its_offset() {
        let before = measured(&[100., 200., 300., 400.]);
        let anchor = Anchor::capture(&before, 375., false).unwrap();
        assert_eq!(anchor, Anchor { row: 2, into: 35. });

        let mut grown_below = before.clone();
        grown_below.set(3, 900.);
        assert_eq!(grown_below.offset(3) - before.offset(3), 0., "sanity: row 3 starts after row 2");
        assert_eq!(anchor.correct_in(&before, &grown_below), 375., "a tail row growing by 500 px does not move the reader's restored scroll_top");

        let mut shrunk_above = before.clone();
        shrunk_above.set(0, 40.);
        let corrected = anchor.correct_in(&before, &shrunk_above);
        assert!((corrected - shrunk_above.offset(anchor.row) - anchor.into).abs() < 0.001, "intra-row offset stays 35 px across an upper row's shrink");

        let mut own_row_grows = before.clone();
        own_row_grows.set(2, 900.);
        let own_corrected = anchor.correct_in(&before, &own_row_grows);
        assert!((own_corrected - own_row_grows.offset(anchor.row) - anchor.into).abs() < 0.001, "intra-row offset also holds when the anchor row itself grows");
    }

    #[test]
    fn tail_text_growth_keeps_selection_and_never_yanks_a_reader_who_is_not_following() {
        use crate::copy::Block;
        use crate::scroll::{Follow, ListMove, ScrollIntent};
        use crate::selection::{self, DocPoint, TextSelection};
        use crate::state::{AssistantPart, ChatItem};

        let item = |text: &str, live: bool| ChatItem::Assistant { id: None, at: String::new(), parts: vec![AssistantPart::Text(text.to_owned())], status: None, usage: None, turns: None, live, meter: None };
        let user = |text: &str| ChatItem::User { id: None, at: String::new(), text: text.to_owned(), attachments: Vec::new(), steered: false, delivery: None, sent_after: 0 };
        let mut items = vec![user("one"), user("two"), item("hello", true)];
        let doc1 = selection::document(&items);
        let point1 = DocPoint { block: 1, offset: 2 };
        let sel1 = TextSelection::new(point1, point1);

        if let ChatItem::Assistant { parts, .. } = &mut items[2] {
            *parts = vec![AssistantPart::Text("hello world, streaming more text".to_owned())];
        }
        let edits: Vec<RowEdit> = Vec::new();
        assert_eq!(remap_block(Block::Assistant(2), &edits), Some(Block::Assistant(2)));
        let doc2 = selection::document(&items);
        assert_eq!(selection::remap_point(&doc1, &doc2, point1, &edits), Some(point1));
        assert_eq!(selection::remap_selection(&doc1, &doc2, sel1, &edits), Some(sel1));

        let mut follow = Follow { following: false, unseen: false };
        let away = follow.on_new_content();
        assert_eq!(away, ListMove::Stay, "tail growth never forces to_bottom while not following");
        assert!(!follow.following && follow.unseen, "new content while away is marked unseen, not yanked");

        let mut was_following = Follow { following: true, unseen: false };
        was_following.on_user_scroll(ScrollIntent::Up, 920., 22.);
        assert!(!was_following.following, "user scroll intent up flips following false immediately, before the next stream frame");
        assert_eq!(was_following.on_new_content(), ListMove::Stay, "the next streamed token does not pull the reader back to bottom");
        let mut returning = Follow { following: false, unseen: true };
        returning.on_user_scroll(ScrollIntent::Down, 10., 22.);
        assert!(returning.following && !returning.unseen, "scrolling back within bottom tolerance picks following up again");

        items.remove(1);
        let remove_edits = vec![RowEdit { at: 1, removed: 1, added: 0 }];
        assert_eq!(remap_block(Block::Assistant(1), &remove_edits), None, "a selected block on a removed row is cleared");
        assert_eq!(remap_block(Block::Assistant(2), &remove_edits), Some(Block::Assistant(1)), "a selected block below shifts up");
        assert_eq!(remap_block(Block::User(0), &remove_edits), Some(Block::User(0)));
        let doc3 = selection::document(&items);
        let cross = TextSelection::new(DocPoint { block: 0, offset: 1 }, DocPoint { block: 1, offset: 1 });
        let mapped = selection::remap_selection(&doc1, &doc3, cross, &remove_edits);
        assert!(mapped.is_none(), "an endpoint on a removed row drops the text range");
        let surviving = TextSelection::new(DocPoint { block: 0, offset: 1 }, DocPoint { block: 0, offset: 2 });
        assert_eq!(selection::remap_selection(&doc1, &doc3, surviving, &remove_edits), Some(surviving));
    }

    #[test]
    fn an_empty_transcript_has_an_empty_window() {
        let h = Heights::default();
        let w = window(&h, 0., 600., OVERSCAN_SCREENS);
        assert_eq!((w.start, w.end, w.total), (0, 0, 0.));
    }

    #[test]
    fn a_row_is_found_by_its_offset_and_the_gap_above_it_belongs_to_it() {
        let h = measured(&[100., 200., 300.]);
        assert_eq!((h.row_at(0.), h.row_at(99.), h.row_at(110.)), (0, 0, 1), "the 20 px gap above a row is the next row's");
        assert_eq!((h.row_at(120.), h.row_at(319.), h.row_at(340.)), (1, 1, 2));
        assert_eq!(h.row_at(640.), 3, "the end of the list is past its last row");
        assert_eq!(h.row_at(9_000.), 3);
    }

    #[test]
    fn before_the_layout_the_rows_built_are_the_readers_not_the_lists_first() {
        let h = measured(&[100.; 40]);
        let foot = window(&h, h.total(), 0., OVERSCAN_SCREENS);
        assert_eq!((foot.start, foot.end), (34, 40), "the rows about to be shown are the newest, so they are the ones a frame measures");
        assert_eq!(foot.total, h.total());
        let top = window(&h, 0., 0., OVERSCAN_SCREENS);
        assert_eq!((top.start, top.end), (0, 6), "a reader kept at the top still gets the first rows");
        let mid = window(&h, h.offset(20), 0., OVERSCAN_SCREENS);
        assert_eq!((mid.start, mid.end), (20, 26), "and a reader held mid-list the rows from their row on");
        let near = window(&h, h.offset(38), 0., OVERSCAN_SCREENS);
        assert_eq!((near.start, near.end), (34, 40), "…backing up at the foot to have six");
        let few = measured(&[100., 200.]);
        assert_eq!((window(&few, 0., 0., OVERSCAN_SCREENS).start, window(&few, 0., 0., OVERSCAN_SCREENS).end), (0, 2), "a list shorter than six rows is built whole");
    }

    #[test]
    fn a_list_followed_at_its_foot_is_not_left_blank_by_what_its_oldest_rows_measured() {
        let mut oldest = Heights::default();
        oldest.prepare(40, 900.);
        for i in 0..FIRST_ROWS {
            oldest.set(i, if i == 2 { 6_000. } else { 100. });
        }
        let total = oldest.total();
        let w = window(&oldest, total - 600., 600., OVERSCAN_SCREENS);
        assert_eq!((w.start, w.end), (38, 40), "the foot's first window then holds two rows, though a screen of the real rows holds six");
        let mut newest = Heights::default();
        newest.prepare(40, 900.);
        let first = window(&newest, newest.total(), 0., OVERSCAN_SCREENS);
        for i in first.start..first.end {
            newest.set(i, 100.);
        }
        let w = window(&newest, newest.total() - 600., 600., OVERSCAN_SCREENS);
        assert_eq!((w.start, w.end), (29, 40), "eleven short rows: a screen in view and one beyond each end");
    }

    #[test]
    fn a_reader_held_past_the_foot_still_gets_the_newest_rows_never_an_empty_window() {
        let h = measured(&[100.; 40]);
        let total = h.total();
        let at_foot = window(&h, total - 600., 600., OVERSCAN_SCREENS);
        let past = window(&h, total + 900., 600., OVERSCAN_SCREENS);
        assert_eq!((past.start, past.end), (at_foot.start, 40), "an offset past the end is the end");
        let tight = window(&h, 1_000_000., 600., 0.);
        assert_eq!((tight.start, tight.end), (34, 40), "with no overscan: one screen of rows");
        let negative = window(&h, -500., 600., OVERSCAN_SCREENS);
        assert_eq!(negative.start, 0);
        for viewport in [600., f32::NAN] {
            let w = window(&h, f32::NAN, viewport, OVERSCAN_SCREENS);
            assert!(w.end > w.start, "an offset that is not a number still builds rows: {w:?}");
        }
        let unknown = window(&h, 10., f32::NAN, OVERSCAN_SCREENS);
        assert_eq!((unknown.start, unknown.end), (0, 6), "a viewport that is not a number is not known");
    }
}
