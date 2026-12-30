//! Text selection over the conversation, as a plain document: the blocks in reading order,
//! each block's rendered text and its row/offset mapping, and the text a range covers.
//!
//! The view shapes the text and supplies its visual rows; this module owns the document
//! order and the byte offsets, so a drag, Ctrl/⌘-A and a copy can all be tested without a
//! window. Blocks are joined the way they read: a blank line between separate messages or
//! Markdown blocks, a newline between list items, and a cell separator inside a table row.

use std::ops::Range;

use crate::markdown::{self, Block as MdBlock, Inline};
use crate::state::{AssistantPart, ChatItem, reminder_subject};

/// What a block is, for the view (a code block uses monospace, a heading is larger).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    User,
    Reminder,
    Paragraph,
    Heading,
    Code,
    ListItem,
    Quote,
    TableCell,
}

/// The text put before a block when the whole document (or a range across blocks) is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Break {
    /// Between separate messages and Markdown blocks.
    Blank,
    /// Between list items and the lines of a table.
    Newline,
    /// Between cells of one table row.
    Cells,
}

impl Break {
    pub fn text(self) -> &'static str {
        match self {
            Break::Blank => "\n\n",
            Break::Newline => "\n",
            Break::Cells => " | ",
        }
    }
}

/// One visual row of a block. `start..end` are byte offsets in the block's text; a soft
/// wrap ends a row without a newline in the text (the next row starts at `end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
}

/// One block of rendered text in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocBlock {
    /// The chat item the block came from.
    pub item: usize,
    /// The ordered part inside an assistant item (0 for a user message).
    pub part: usize,
    pub kind: BlockKind,
    /// The block's text, shared: a document is copied when one of its items changes (the
    /// reply that streams), and copying the texts would cost the whole conversation
    /// (261204-iS1F).
    pub text: std::sync::Arc<str>,
    /// What separates this block from the one before it.
    pub break_before: Break,
    /// Visual rows when the view has laid the block out; hard lines until then.
    pub rows: Vec<Row>,
}

impl DocBlock {
    pub fn new(item: usize, part: usize, kind: BlockKind, text: impl Into<std::sync::Arc<str>>, break_before: Break) -> Self {
        let text = text.into();
        let rows = hard_rows(&text);
        Self { item, part, kind, text, break_before, rows }
    }

    /// The same block with rows measured by the view (soft wraps included).
    pub fn with_rows(mut self, rows: Vec<Row>) -> Self {
        if !rows.is_empty() {
            self.rows = rows;
        }
        self
    }

    /// The row a byte offset falls on (the last row for an offset past the end).
    pub fn row_of(&self, offset: usize) -> usize {
        self.rows.iter().position(|r| offset <= r.end).unwrap_or(self.rows.len().saturating_sub(1))
    }

    /// The byte offset a row starts at.
    pub fn row_start(&self, row: usize) -> usize {
        self.rows.get(row).map(|r| r.start).unwrap_or(self.text.len())
    }
}

/// Rows from the text's hard newlines (the view replaces these with shaped rows).
fn hard_rows(text: &str) -> Vec<Row> {
    if text.is_empty() {
        return vec![Row { start: 0, end: 0 }];
    }
    let mut rows = Vec::new();
    let mut start = 0usize;
    for (i, ch) in text.char_indices() {
        if ch == '\n' {
            rows.push(Row { start, end: i });
            start = i + 1;
        }
    }
    rows.push(Row { start, end: text.len() });
    rows
}

/// A point in the document: a block and a byte offset into its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DocPoint {
    pub block: usize,
    pub offset: usize,
}

/// A selection: where the drag began and where it is now. Either end may be earlier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSelection {
    pub anchor: DocPoint,
    pub focus: DocPoint,
}

impl TextSelection {
    pub fn new(anchor: DocPoint, focus: DocPoint) -> Self {
        Self { anchor, focus }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.focus
    }
}

/// The whole conversation as selectable text, in reading order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Doc {
    pub blocks: Vec<DocBlock>,
}

impl Doc {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// The byte offset in the joined document where a block's text starts.
    pub fn start_of_block(&self, block: usize) -> usize {
        let mut at = 0usize;
        for (i, b) in self.blocks.iter().enumerate() {
            if i > 0 {
                at += b.break_before.text().len();
            }
            if i == block {
                return at;
            }
            at += b.text.len();
        }
        at
    }

    /// The byte offset just past a block's text.
    pub fn end_of_block(&self, block: usize) -> usize {
        self.blocks.get(block).map(|b| self.start_of_block(block) + b.text.len()).unwrap_or_else(|| self.start_of_block(self.blocks.len()))
    }

    /// The whole document as one string.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (i, b) in self.blocks.iter().enumerate() {
            if i > 0 {
                out.push_str(b.break_before.text());
            }
            out.push_str(&b.text);
        }
        out
    }

    /// A selection covering the whole document, if it has any blocks.
    pub fn all(&self) -> Option<TextSelection> {
        let last = self.blocks.len().checked_sub(1)?;
        Some(TextSelection::new(DocPoint { block: 0, offset: 0 }, DocPoint { block: last, offset: self.blocks[last].text.len() }))
    }

    /// The global byte offset of a point (clamped to its block).
    pub fn offset(&self, p: DocPoint) -> Option<usize> {
        let b = self.blocks.get(p.block)?;
        Some(self.start_of_block(p.block) + p.offset.min(b.text.len()))
    }

    /// The block and local offset at a global byte offset.
    pub fn point(&self, global: usize) -> Option<DocPoint> {
        let last = self.blocks.len().checked_sub(1)?;
        let mut at = 0usize;
        for (i, b) in self.blocks.iter().enumerate() {
            if i > 0 {
                at += b.break_before.text().len();
            }
            if global < at {
                return Some(DocPoint { block: i, offset: 0 });
            }
            if global <= at + b.text.len() {
                return Some(DocPoint { block: i, offset: global - at });
            }
            at += b.text.len();
        }
        Some(DocPoint { block: last, offset: self.blocks[last].text.len() })
    }

    /// Anchor and focus in reading order, whichever way the drag went.
    pub fn ordered(&self, sel: TextSelection) -> (DocPoint, DocPoint) {
        let a = self.offset(sel.anchor).unwrap_or(0);
        let b = self.offset(sel.focus).unwrap_or(0);
        if a <= b {
            (sel.anchor, sel.focus)
        } else {
            (sel.focus, sel.anchor)
        }
    }

    /// The text a range covers. Every block between the ends contributes; the break before
    /// each block after the first is kept, so separate messages/blocks read with blank lines.
    pub fn selection_text(&self, sel: TextSelection) -> Option<String> {
        if sel.is_empty() || self.blocks.is_empty() {
            return None;
        }
        let (a, b) = self.ordered(sel);
        let mut out = String::new();
        let mut started = false;
        for i in a.block..=b.block.min(self.blocks.len().saturating_sub(1)) {
            let block = &self.blocks[i];
            let start = if i == a.block { a.offset.min(block.text.len()) } else { 0 };
            let end = if i == b.block { b.offset.min(block.text.len()) } else { block.text.len() };
            if end < start {
                continue;
            }
            if started {
                out.push_str(block.break_before.text());
            }
            out.push_str(&block.text[start..end]);
            started = true;
        }
        Some(out)
    }

    /// The part of a block a selection covers, for painting its highlight.
    pub fn slice_for_block(&self, block: usize, sel: TextSelection) -> Option<Range<usize>> {
        if sel.is_empty() {
            return None;
        }
        let (a, b) = self.ordered(sel);
        if block < a.block || block > b.block {
            return None;
        }
        let text = &self.blocks.get(block)?.text;
        let start = if block == a.block { a.offset.min(text.len()) } else { 0 };
        let end = if block == b.block { b.offset.min(text.len()) } else { text.len() };
        (end > start).then_some(start..end)
    }

    /// The first block that came from an item (and, for an assistant, its part).
    pub fn first_block(&self, item: usize, part: usize) -> Option<usize> {
        self.blocks.iter().position(|b| b.item == item && b.part == part)
    }

    /// The number of blocks that came from an item.
    pub fn blocks_of(&self, item: usize) -> usize {
        self.blocks.iter().filter(|b| b.item == item).count()
    }
}

/// The conversation as it is read: user messages and the text parts of assistant replies,
/// in order. Tool rows are not part of this document; they have their own Copy controls.
///
/// `cache` is the transcript's parsed Markdown when the caller has one (`document_with`): the
/// frame that draws the chat asks for this document on every frame, and parsing each reply
/// again for it was the second half of the per-frame cost (261204). A one-off read (a copy, a
/// shortcut) passes `None` and parses here.
pub fn document(items: &[ChatItem]) -> Doc {
    document_with(items, None)
}

pub fn remap_point(old: &Doc, new: &Doc, point: DocPoint, edits: &[crate::viewport::RowEdit]) -> Option<DocPoint> {
    let b = old.blocks.get(point.block)?;
    let row = crate::viewport::remap_row(b.item, edits)?;
    let ordinal = old.blocks[..point.block].iter().filter(|c| c.item == b.item && c.part == b.part && c.kind == b.kind).count();
    let block = new.blocks.iter().enumerate().filter(|(_, c)| c.item == row && c.part == b.part && c.kind == b.kind).nth(ordinal).map(|(i, _)| i)
        .or_else(|| new.first_block(row, b.part))
        .or_else(|| new.blocks.iter().position(|c| c.item == row))?;
    let text = &new.blocks[block].text;
    let mut offset = point.offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    Some(DocPoint { block, offset })
}

pub fn remap_selection(old: &Doc, new: &Doc, sel: TextSelection, edits: &[crate::viewport::RowEdit]) -> Option<TextSelection> {
    Some(TextSelection {
        anchor: remap_point(old, new, sel.anchor, edits)?,
        focus: remap_point(old, new, sel.focus, edits)?,
    })
}

pub fn task_header(title: &str, id: &str) -> Doc {
    Doc {
        blocks: vec![
            DocBlock::new(0, 0, BlockKind::Heading, title, Break::Blank),
            DocBlock::new(0, 1, BlockKind::Code, id, Break::Newline),
        ],
    }
}

pub fn header_hash(title: &str, id: &str) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    let mut bytes = |text: &str| {
        for b in text.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x100000001b3);
    };
    bytes(title);
    bytes(id);
    h
}

pub fn word_at(text: &str, offset: usize) -> Range<usize> {
    let mut at = offset.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let Some((last, _)) = text.char_indices().next_back() else {
        return at..at;
    };
    let probe = if at < text.len() { at } else { last };
    if !text[probe..].chars().next().is_some_and(word) {
        return at..at;
    }
    let mut start = probe;
    while start > 0 {
        let Some(c) = text[..start].chars().next_back() else { break };
        if !word(c) {
            break;
        }
        start -= c.len_utf8();
    }
    let mut end = probe;
    while let Some(c) = text[end..].chars().next() {
        if !word(c) {
            break;
        }
        end += c.len_utf8();
    }
    while text[start..end].starts_with('-') {
        start += 1;
    }
    while text[start..end].ends_with('-') {
        end -= 1;
    }
    start..end
}

/// `document`, taking the block trees from `cache` when one is given.
pub fn document_with(items: &[ChatItem], cache: Option<&std::cell::RefCell<markdown::Cache>>) -> Doc {
    let mut blocks = Vec::new();
    for i in 0..items.len() {
        item_blocks(items, i, cache, &mut blocks);
    }
    Doc { blocks }
}

/// One item's blocks, appended to `out`. `document_with` walks the conversation with it, and a
/// frame where only one item moved rebuilds that item alone (`update_item`, 261204-iS1F).
fn item_blocks(items: &[ChatItem], i: usize, cache: Option<&std::cell::RefCell<markdown::Cache>>, out: &mut Vec<DocBlock>) {
    match &items[i] {
        ChatItem::User { text, .. } => {
            if !text.is_empty() {
                out.push(DocBlock::new(i, 0, BlockKind::User, text.clone(), Break::Blank));
            }
        }
        ChatItem::Reminder { text, source, .. } => {
            let subject = reminder_subject(source);
            out.push(DocBlock::new(i, 0, BlockKind::Reminder, if text.is_empty() { subject } else { format!("{subject}\n{text}") }, Break::Blank));
        }
        ChatItem::Assistant { parts, .. } => {
            for (p, part) in parts.iter().enumerate() {
                if let AssistantPart::Text(text) = part {
                    if text.is_empty() {
                        continue;
                    }
                    let parsed;
                    let md: &[MdBlock] = match cache {
                        Some(cache) => {
                            parsed = cache.borrow_mut().blocks(text);
                            &parsed[..]
                        }
                        None => &markdown::parse(text)[..],
                    };
                    push_markdown(md, i, p, out, true);
                }
            }
        }
        ChatItem::Gap { .. } => {}
    }
}

/// Rebuild one item's blocks in place, keeping every block before it: a streaming reply
/// changes one item per frame, and the rest of the conversation did not move (261204-iS1F).
pub fn update_item(doc: &mut Doc, items: &[ChatItem], i: usize, cache: Option<&std::cell::RefCell<markdown::Cache>>) {
    doc.blocks.retain(|b| b.item < i);
    item_blocks(items, i, cache, &mut doc.blocks);
}

/// A cheap identity for one item: what the document reads out of it (its text, its parts'
/// texts, a tool row's arguments and result). A frame compares it with the item's own hash
/// from the last frame to tell which item moved; nothing else is scanned (261204-iS1F).
pub fn item_hash(item: &ChatItem) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    let mut bytes = |text: &str| {
        for b in text.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x100000001b3);
    };
    match item {
        ChatItem::User { at, text, steered, attachments, .. } => {
            bytes(at);
            bytes(text);
            bytes(if *steered { "1" } else { "0" });
            for a in attachments {
                bytes(a);
            }
        }
        ChatItem::Reminder { at, text, source, .. } => {
            bytes(at);
            bytes(text);
            bytes(&source.kind);
            bytes(&source.subscription);
            bytes(&source.condition);
            bytes(&source.coalesced.to_string());
        }
        ChatItem::Assistant { at, parts, live, status, .. } => {
            bytes(at);
            bytes(if *live { "1" } else { "0" });
            bytes(status.as_deref().unwrap_or(""));
            for part in parts {
                match part {
                    AssistantPart::Text(text) => bytes(text),
                    AssistantPart::Thinking(text) => bytes(text),
                    AssistantPart::Files(files) => {
                        for f in files {
                            bytes(&f.id);
                            bytes(&f.name);
                            bytes(&f.path);
                        }
                    }
                    AssistantPart::Tool(tool) => {
                        bytes(&tool.name);
                        bytes(&tool.arg);
                        bytes(tool.result.as_deref().unwrap_or(""));
                        bytes(&if tool.ended() { "1".to_owned() } else { tool.ended_ms.unwrap_or(0).to_string() });
                    }
                }
            }
        }
        ChatItem::Gap { missing, before } => {
            bytes(&missing.to_string());
            bytes(&before.to_string());
        }
    }
    h
}

fn push_markdown(bs: &[MdBlock], item: usize, part: usize, out: &mut Vec<DocBlock>, top: bool) {
    for b in bs {
        match b {
            MdBlock::Paragraph(inl) => push_text(out, item, part, BlockKind::Paragraph, inl, if top { Break::Blank } else { Break::Newline }),
            MdBlock::Heading(_, inl) => push_text(out, item, part, BlockKind::Heading, inl, if top { Break::Blank } else { Break::Newline }),
            MdBlock::Code { text, .. } => out.push(DocBlock::new(item, part, BlockKind::Code, text.clone(), if top { Break::Blank } else { Break::Newline })),
            MdBlock::Quote(inner) => {
                let before = out.len();
                push_markdown(inner, item, part, out, false);
                if out.len() > before {
                    out[before].kind = BlockKind::Quote;
                }
            }
            MdBlock::List { items, .. } => {
                for item_blocks in items {
                    let before = out.len();
                    push_markdown(item_blocks, item, part, out, false);
                    if out.len() > before {
                        out[before].kind = BlockKind::ListItem;
                    }
                }
            }
            MdBlock::Rule => {}
            MdBlock::Table { rows } => {
                for (r, cells) in rows.iter().enumerate() {
                    for (c, cell) in cells.iter().enumerate() {
                        let brk = if r == 0 && c == 0 {
                            if top { Break::Blank } else { Break::Newline }
                        } else if c == 0 {
                            Break::Newline
                        } else {
                            Break::Cells
                        };
                        out.push(DocBlock::new(item, part, BlockKind::TableCell, markdown::plain(cell), brk));
                    }
                }
            }
        }
    }
}

fn push_text(out: &mut Vec<DocBlock>, item: usize, part: usize, kind: BlockKind, inl: &[Inline], brk: Break) {
    // Keep even an empty heading/paragraph: the view draws a leaf for it, so skipping it
    // here would shift every later block index.
    out.push(DocBlock::new(item, part, kind, markdown::plain(inl), brk));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ChatItem, ToolRow};

    fn user(text: &str) -> ChatItem {
        ChatItem::User { id: None, at: "t".into(), text: text.into(), attachments: vec![], steered: false, delivery: None, sent_after: 0 }
    }

    fn assistant(parts: Vec<AssistantPart>) -> ChatItem {
        ChatItem::Assistant { id: None, at: "t".into(), parts, status: None, usage: None, turns: None, live: false, meter: None }
    }

    fn text(t: &str) -> AssistantPart {
        AssistantPart::Text(t.into())
    }

    /// The document the chat draws is built every frame; with the transcript's cache it parses
    /// each reply once, and a one-off read without one gives the same document (261204).
    #[test]
    fn the_document_takes_the_replies_from_the_cache_it_is_given() {
        let items = vec![
            user("a question"),
            assistant(vec![text("# An answer\n\nWith **prose**, a list:\n\n- one\n- two"), text("and a second part\n\n```rs\nfn f() {}\n```")]),
        ];
        let cache = std::cell::RefCell::new(markdown::Cache::default());
        let first = document_with(&items, Some(&cache));
        assert_eq!(cache.borrow().parses(), 2, "the two text parts parsed once each");
        for _ in 0..5 {
            assert_eq!(document_with(&items, Some(&cache)), first, "the same document every frame");
        }
        assert_eq!(cache.borrow().parses(), 2, "five more frames parsed nothing");
        assert_eq!(document(&items), first, "a one-off read (a copy, a shortcut) gives the same document");
        assert_eq!(first.text(), "a question\n\nAn answer\n\nWith prose, a list:\none\ntwo\n\nand a second part\n\nfn f() {}", "…with the same text");
    }

    fn point(doc: &Doc, block: usize, offset: usize) -> DocPoint {
        let _ = doc;
        DocPoint { block, offset }
    }

    #[test]
    fn blocks_read_in_order_with_blank_lines_between_them() {
        let items = vec![
            user("please run it"),
            assistant(vec![text("First line.\n\nSecond paragraph.")]),
        ];
        let doc = document(&items);
        assert_eq!(doc.blocks.len(), 3);
        assert_eq!(doc.text(), "please run it\n\nFirst line.\n\nSecond paragraph.");
        assert_eq!(doc.blocks[0].kind, BlockKind::User);
        assert_eq!(doc.blocks[1].kind, BlockKind::Paragraph);
        assert_eq!(doc.blocks[2].kind, BlockKind::Paragraph);
        assert_eq!(doc.start_of_block(1), "please run it\n\n".len());
    }

    #[test]
    fn a_list_reads_item_after_item_and_a_table_row_keeps_its_cells() {
        let items = vec![assistant(vec![text("- one\n- two\n\n| a | b |\n|---|---|\n| c | d |")])];
        let doc = document(&items);
        assert_eq!(doc.blocks.iter().map(|b| &*b.text).collect::<Vec<_>>(), vec!["one", "two", "a", "b", "c", "d"]);
        assert_eq!(doc.text(), "one\ntwo\n\na | b\nc | d");
    }

    #[test]
    fn a_range_takes_what_the_drag_covers_and_nothing_outside_it() {
        let items = vec![user("alpha beta"), assistant(vec![text("gamma\n\ndelta")])];
        let doc = document(&items);
        assert_eq!(doc.blocks.len(), 3);
        let sel = TextSelection::new(point(&doc, 0, 6), point(&doc, 1, 5));
        assert_eq!(doc.selection_text(sel).as_deref(), Some("beta\n\ngamma"));
        let reversed = TextSelection::new(point(&doc, 1, 5), point(&doc, 0, 6));
        assert_eq!(doc.selection_text(reversed).as_deref(), Some("beta\n\ngamma"), "a backwards drag gives the same text");

        let all = doc.all().unwrap();
        assert_eq!(doc.selection_text(all).as_deref(), Some("alpha beta\n\ngamma\n\ndelta"));
        assert_eq!(doc.slice_for_block(0, all), Some(0..10));
        assert_eq!(doc.slice_for_block(1, all), Some(0..5));
        assert_eq!(doc.slice_for_block(2, all), Some(0..5));
    }

    #[test]
    fn points_and_offsets_round_trip_across_block_breaks() {
        let doc = document(&[user("ab"), assistant(vec![text("cd")])]);
        assert_eq!(doc.text(), "ab\n\ncd");
        assert_eq!(doc.offset(point(&doc, 0, 2)), Some(2));
        assert_eq!(doc.offset(point(&doc, 1, 0)), Some(4));
        assert_eq!(doc.point(0), Some(point(&doc, 0, 0)));
        assert_eq!(doc.point(2), Some(point(&doc, 0, 2)));
        assert_eq!(doc.point(3), Some(point(&doc, 1, 0)), "an offset inside the separator reads as the next block");
        assert_eq!(doc.point(5), Some(point(&doc, 1, 1)));
        assert_eq!(doc.point(99), Some(point(&doc, 1, 2)));
    }

    #[test]
    fn rows_map_offsets_to_the_row_that_shows_them() {
        let block = DocBlock::new(0, 0, BlockKind::Code, "one\ntwo\nthree", Break::Blank);
        assert_eq!(block.rows.len(), 3);
        assert_eq!(block.row_of(0), 0);
        assert_eq!(block.row_of(2), 0);
        assert_eq!(block.row_of(3), 0, "the newline belongs to the row it ends");
        assert_eq!(block.row_of(4), 1);
        assert_eq!(block.row_of(99), 2);
        assert_eq!(block.row_start(1), 4);
        let wrapped = block.clone().with_rows(vec![Row { start: 0, end: 3 }, Row { start: 3, end: 7 }, Row { start: 7, end: 13 }]);
        assert_eq!(wrapped.row_of(5), 1, "a soft wrap is a row too");
    }

    #[test]
    fn an_empty_reply_and_a_tool_only_turn_contribute_no_text() {
        let mut t = ToolRow::start("bash", "ls", 0);
        t.finish("ok", 1);
        let items = vec![assistant(vec![AssistantPart::Tool(t)]), assistant(vec![])];
        let doc = document(&items);
        assert!(doc.is_empty());
        assert_eq!(doc.all(), None);
        assert_eq!(doc.selection_text(TextSelection::new(point(&doc, 0, 0), point(&doc, 0, 1))), None);
    }

    #[test]
    fn text_after_a_tool_is_its_own_block_and_keeps_the_answer_last() {
        let mut t = ToolRow::start("bash", "ls", 0);
        t.finish("ok", 1);
        let items = vec![assistant(vec![text("before"), AssistantPart::Tool(t), text("after")])];
        let doc = document(&items);
        assert_eq!(doc.blocks.iter().map(|b| &*b.text).collect::<Vec<_>>(), vec!["before", "after"]);
        assert_eq!(doc.blocks[0].item, 0);
        assert_eq!(doc.blocks[0].part, 0);
        assert_eq!(doc.blocks[1].part, 2);
    }

    #[test]
    fn a_task_header_reads_its_title_then_its_id() {
        let doc = task_header("Sort the rail", "261211-M1v7");
        assert_eq!(doc.blocks.iter().map(|b| &*b.text).collect::<Vec<_>>(), vec!["Sort the rail", "261211-M1v7"]);
        assert_eq!(doc.text(), "Sort the rail\n261211-M1v7");
        let all = doc.all().expect("a header always has its two blocks");
        assert_eq!(doc.selection_text(all).as_deref(), Some("Sort the rail\n261211-M1v7"));
        assert_eq!(doc.slice_for_block(0, all), Some(0..13));
        assert_eq!(doc.slice_for_block(1, all), Some(0..11));
        let id = TextSelection::new(point(&doc, 1, 0), point(&doc, 1, 11));
        assert_eq!(doc.selection_text(id).as_deref(), Some("261211-M1v7"));
    }

    #[test]
    fn a_header_hash_follows_the_text_it_was_taken_from() {
        assert_eq!(header_hash("Sort the rail", "261211-M1v7"), header_hash("Sort the rail", "261211-M1v7"));
        assert_ne!(header_hash("Sort the rail", "261211-M1v7"), header_hash("Sort the rail", "261211-JpZI"));
        assert_ne!(header_hash("Sort the rail", "261211-M1v7"), header_hash("Sort the rails", "261211-M1v7"));
        assert_ne!(header_hash("a", "bc"), header_hash("ab", "c"));
    }

    #[test]
    fn a_double_click_takes_the_word_under_the_pointer() {
        assert_eq!(word_at("Sort the rail", 6), 5..8);
        assert_eq!(word_at("Sort the rail", 5), 5..8);
        assert_eq!(word_at("Sort the rail", 13), 9..13);
        assert_eq!(word_at("Sort the rail", 4), 4..4);
        assert_eq!(word_at("261211-M1v7", 0), 0..11);
        assert_eq!(word_at("261211-M1v7", 7), 0..11);
        assert_eq!(word_at("261211-M1v7", 11), 0..11);
        assert_eq!(word_at("- lead -", 2), 2..6);
        assert_eq!(word_at("a - b", 2), 3..3);
        assert_eq!(word_at("café x", 4), 0..5);
        assert_eq!(word_at("", 0), 0..0);
        assert_eq!(word_at("word", 99), 0..4);
    }
}
