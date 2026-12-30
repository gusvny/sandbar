//! A small Markdown parser: Markdown text into a block tree with inline spans, for the
//! chat and the task description. Pure; anything it does not understand stays as text,
//! nothing is dropped. Covers paragraphs, headings 1–6, bullet and numbered lists with
//! nesting, fenced code blocks, block quotes, horizontal rules, tables, and inline code,
//! bold, italic, links, bare URLs, hard line breaks and backslash escapes.

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    /// `items` holds each item's blocks; a nested list is a `List` among them.
    List { ordered: bool, start: u64, items: Vec<Vec<Block>> },
    Code { lang: Option<String>, text: String },
    Quote(Vec<Block>),
    Rule,
    /// The header row first. Short rows are padded with empty cells.
    Table { rows: Vec<Vec<Vec<Inline>>> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(String),
    Code(String),
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Link { text: Vec<Inline>, url: String },
    /// A hard line break.
    Break,
}

/// A text's block tree as it is drawn, and the cache that keeps it: one parse per text, however
/// many frames draw it.
///
/// Why it exists: the chat drew an assistant message by calling `parse` on its text, and the
/// selection document did it again, on every frame — so the cost of a frame grew with the whole
/// conversation, and typing in the composer (one keystroke, one frame) re-parsed the transcript
/// behind it (261204). With a `Cache` a frame parses only the text that changed: in practice
/// the streaming message, once per frame.
///
/// `Clone` shares nothing (a copy of the map of `Rc`s); the chat keeps ONE cache behind an
/// `Rc<RefCell<…>>` in its `ChatState`, which `AppState::chat` hands out as a clone.
#[derive(Debug, Clone, Default)]
pub struct Cache {
    entries: std::collections::BTreeMap<u64, Kept>,
    /// How many texts this cache had to parse: a text drawn from the cache does not show
    /// here, a text that changed does (the chat's tests read it).
    parses: u64,
    /// The clock the least-recently-used order is kept by.
    tick: u64,
}

/// One text's block tree, with what says it is still the tree of the text asked for.
#[derive(Debug, Clone)]
struct Kept {
    len: usize,
    /// The tick this text was last asked for at.
    tick: u64,
    blocks: std::rc::Rc<Vec<Block>>,
}

/// Two caches are equal when they hold the same texts: the counters and the order are
/// bookkeeping, not what a transcript says.
impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.blocks == other.blocks
    }
}

impl PartialEq for Cache {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

/// The hash a text is kept by: FNV-1a over its bytes (a walk of the text, far less than
/// parsing it).
pub fn text_hash(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        h ^= u64::from(*byte);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

impl Cache {
    /// The block tree of `text`: the kept one when this text was drawn before, else the parse,
    /// which is kept (the least recently used text goes when the cache is full).
    pub fn blocks(&mut self, text: &str) -> std::rc::Rc<Vec<Block>> {
        let key = text_hash(text);
        self.tick += 1;
        let tick = self.tick;
        if let Some(kept) = self.entries.get_mut(&key) {
            if kept.len == text.len() {
                kept.tick = tick;
                return kept.blocks.clone();
            }
        }
        let blocks = std::rc::Rc::new(parse(text));
        self.parses += 1;
        self.entries.insert(key, Kept { len: text.len(), tick, blocks: blocks.clone() });
        while self.entries.len() > CACHE_MAX {
            let oldest = self.entries.iter().min_by_key(|(_, k)| k.tick).map(|(key, _)| *key);
            let Some(oldest) = oldest else { break };
            self.entries.remove(&oldest);
        }
        blocks
    }

    /// How many texts this cache had to parse (the chat's tests assert that typing does not move
    /// it, and that a streamed change moves it by one).
    pub fn parses(&self) -> u64 {
        self.parses
    }

    /// How many texts it keeps now.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Forget every text: another session's (or another project's) transcript is not this
    /// one's.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// How many texts a transcript's cache keeps: a long conversation (the ticket's 200 messages
/// fit), with room for the churn of one streaming answer — each chunk makes a new text and the
/// one before it is never asked for again. The least recently used text goes when it is full,
/// so a long answer or a long session cannot grow the cache without bound, and a session change
/// empties it. A transcript longer than this keeps the frames right for the texts it holds and
/// re-parses the ones that fell out: the same cost as before the cache, never a wrong tree.
pub const CACHE_MAX: usize = 256;

#[cfg(any(test, feature = "fixtures"))]
mod counted {
    use std::cell::Cell;

    thread_local! {
        /// How many texts this thread has parsed. A window draws its frames on one thread, so a
        /// frame that re-parses the transcript shows here — and it counts every parse, wherever
        /// it comes from (`parse` itself), so a path that keeps its own tree cannot hide one.
        /// Kept for the tests (the `fixtures` feature is what `--features ui-tests` turns on).
        static PARSES: Cell<u64> = Cell::new(0);
    }

    pub fn add() {
        PARSES.with(|p| p.set(p.get() + 1));
    }

    pub fn get() -> u64 {
        PARSES.with(|p| p.get())
    }
}

/// How many texts this thread has parsed so far: the instrument the chat's tests use to assert
/// that typing does not re-parse the transcript (a build without `fixtures` counts nothing).
#[cfg(any(test, feature = "fixtures"))]
pub fn parses() -> u64 {
    counted::get()
}

pub fn parse(md: &str) -> Vec<Block> {
    #[cfg(any(test, feature = "fixtures"))]
    counted::add();
    let normalized = md.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    blocks(&lines)
}

fn blocks(lines: &[&str]) -> Vec<Block> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        let indent = line.len() - trimmed.len();
        if indent >= 4 {
            // An indented chunk after a blank line is a paragraph here (not a code block):
            // shown as text, never dropped.
            let (para, next) = paragraph(lines, i);
            out.push(para);
            i = next;
            continue;
        }
        // Fenced code.
        if let Some((fence_ch, fence_len)) = fence_open(trimmed) {
            let lang = trimmed[fence_len..].trim();
            let lang = if lang.is_empty() { None } else { Some(lang.split_whitespace().next().unwrap_or("").to_owned()) };
            let mut body = Vec::new();
            let mut j = i + 1;
            while j < lines.len() && !fence_close(lines[j], fence_ch, fence_len) {
                body.push(lines[j]);
                j += 1;
            }
            // An unclosed fence runs to the end of the text (its last empty line dropped).
            let mut text = body.join("\n");
            if j >= lines.len() && text.ends_with('\n') {
                text.pop();
            }
            out.push(Block::Code { lang, text });
            i = (j + 1).min(lines.len());
            continue;
        }
        // Heading (a space or the end after the hashes; at most six).
        let hashes = trimmed.len() - trimmed.trim_start_matches('#').len();
        if hashes >= 1 && hashes <= 6 && (trimmed[hashes..].is_empty() || trimmed[hashes..].starts_with(' ') || trimmed[hashes..].starts_with('\t')) {
            let text = trimmed[hashes..].trim();
            let text = text.trim_end_matches('#').trim_end();
            out.push(Block::Heading(hashes as u8, inlines(text)));
            i += 1;
            continue;
        }
        // Horizontal rule.
        if is_rule(trimmed) {
            out.push(Block::Rule);
            i += 1;
            continue;
        }
        // Block quote.
        if trimmed.starts_with('>') {
            let mut inner = Vec::new();
            let mut j = i;
            while j < lines.len() {
                let t = lines[j].trim_start();
                if t.starts_with('>') {
                    let rest = &t[1..];
                    inner.push(rest.strip_prefix(' ').unwrap_or(rest));
                    j += 1;
                } else if !t.is_empty() && !inner.is_empty() && !starts_block(lines, j) {
                    inner.push(lines[j].trim_start()); // lazy continuation
                    j += 1;
                } else {
                    break;
                }
            }
            out.push(Block::Quote(blocks(&inner)));
            i = j;
            continue;
        }
        // Table: a row with a pipe, then a separator row.
        if line.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            let header = split_cells(line);
            let cols = header.len();
            let mut rows: Vec<Vec<Vec<Inline>>> = vec![header.into_iter().map(|c| inlines(&c)).collect()];
            let mut j = i + 2;
            while j < lines.len() && !lines[j].trim().is_empty() && lines[j].contains('|') && !starts_block(lines, j) {
                let mut cells: Vec<Vec<Inline>> = split_cells(lines[j]).into_iter().map(|c| inlines(&c)).collect();
                cells.resize(cols, Vec::new());
                rows.push(cells);
                j += 1;
            }
            out.push(Block::Table { rows });
            i = j;
            continue;
        }
        // List.
        if let Some((marker_indent, _width, ordered, start)) = list_marker(line) {
            let mut items: Vec<Vec<Block>> = Vec::new();
            let mut j = i;
            let mut ordered_all = ordered;
            let mut first = true;
            let mut start_all = start;
            while j < lines.len() {
                let l = lines[j];
                let t = l.trim_start();
                if t.is_empty() {
                    // A blank line ends the list unless the next line is still part of it.
                    let next = lines[j + 1..].iter().find(|x| !x.trim().is_empty());
                    let continues = match next {
                        Some(n) => leading_spaces(n) >= marker_indent + 1 || list_marker(n).is_some_and(|(mi, _, o, _)| mi >= marker_indent && o == ordered),
                        None => false,
                    };
                    if continues {
                        j += 1;
                        continue;
                    }
                    break;
                }
                match list_marker(l) {
                    // A sibling marker sits at the list's own indent (a deeper one is part of
                    // the item above, consumed with its lines).
                    // Another kind of marker (bullets after numbers) starts a new list.
                    Some((mi, w, o, s)) if mi <= marker_indent && o == ordered => {
                        let content_indent = mi + w;
                        let mut item_lines: Vec<String> = vec![l[content_indent..].to_owned()];
                        let mut k = j + 1;
                        while k < lines.len() {
                            let t2 = lines[k];
                            if t2.trim().is_empty() {
                                // keep a blank inside the item when more indented text follows
                                let after = lines[k + 1..].iter().find(|x| !x.trim().is_empty());
                                let goes_on = match after {
                                    Some(a) => leading_spaces(a) >= content_indent || list_marker(a).is_some_and(|(m, _, _, _)| m >= content_indent),
                                    None => false,
                                };
                                if goes_on {
                                    item_lines.push(String::new());
                                    k += 1;
                                    continue;
                                }
                                break;
                            }
                            let ls = leading_spaces(t2);
                            if ls >= content_indent {
                                item_lines.push(t2[content_indent.min(t2.len() - t2.trim_start().len())..].to_owned());
                                k += 1;
                            } else if ls > mi && !starts_block(lines, k) {
                                // lazily continued paragraph text
                                item_lines.push(t2.trim_start().to_owned());
                                k += 1;
                            } else {
                                break;
                            }
                        }
                        let refs: Vec<&str> = item_lines.iter().map(String::as_str).collect();
                        items.push(blocks(&refs));
                        if first {
                            ordered_all = o;
                            start_all = s;
                            first = false;
                        }
                        j = k;
                    }
                    _ => break,
                }
            }
            if !items.is_empty() {
                out.push(Block::List { ordered: ordered_all, start: start_all, items });
                i = j;
                continue;
            }
        }
        // Paragraph.
        let (para, next) = paragraph(lines, i);
        out.push(para);
        i = next;
    }
    out
}

/// A paragraph from line `i` until a blank line or the start of another block.
fn paragraph(lines: &[&str], i: usize) -> (Block, usize) {
    let mut parts: Vec<Inline> = Vec::new();
    let mut j = i;
    while j < lines.len() {
        let l = lines[j];
        if l.trim().is_empty() {
            break;
        }
        if j > i && starts_block(lines, j) {
            break;
        }
        // A hard break: two trailing spaces or a backslash at the end of the line.
        let hard = l.ends_with("  ") || (l.ends_with('\\') && !l.ends_with("\\\\") && !inlines(l.trim_end()).last().is_some_and(|x| matches!(x, Inline::Code(_)) && false));
        let t = if l.ends_with('\\') && !l.ends_with("\\\\") { l.trim_end().strip_suffix('\\').unwrap_or(l.trim_end()) } else { l.trim_end() };
        parts.extend(inlines(t));
        j += 1;
        if j < lines.len() && !lines[j].trim().is_empty() && !starts_block(lines, j) {
            parts.push(if hard { Inline::Break } else { Inline::Text(" ".into()) });
        }
    }
    (Block::Paragraph(merge_text(parts)), j)
}

/// Whether the line begins a block of its own (ends a paragraph).
fn starts_block(lines: &[&str], j: usize) -> bool {
    let t = lines[j].trim_start();
    fence_open(t).is_some()
        || (t.starts_with('#') && { let h = t.len() - t.trim_start_matches('#').len(); h <= 6 && (t[h..].is_empty() || t[h..].starts_with(' ')) })
        || is_rule(t)
        || t.starts_with('>')
        || (lines[j].contains('|') && j + 1 < lines.len() && is_table_separator(lines[j + 1]))
        // A bullet can interrupt a paragraph; an ordered one only with 1.
        || list_marker(lines[j]).is_some_and(|(_, _, o, s)| !o || s == 1)
}

fn fence_open(t: &str) -> Option<(char, usize)> {
    let c = t.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let n = t.chars().take_while(|x| *x == c).count();
    (n >= 3).then_some((c, n))
}

fn fence_close(line: &str, c: char, n: usize) -> bool {
    let t = line.trim();
    t.chars().take_while(|x| *x == c).count() >= n && t.chars().all(|x| x == c)
}

fn is_rule(t: &str) -> bool {
    let Some(c) = t.chars().next() else { return false };
    if c != '-' && c != '*' && c != '_' {
        return false;
    }
    let mut count = 0;
    for ch in t.chars() {
        if ch == c {
            count += 1;
        } else if ch == ' ' || ch == '\t' {
            continue;
        } else {
            return false;
        }
    }
    count >= 3
}

/// `(|---|:---:|---:|)` with an optional outer pipe.
fn is_table_separator(line: &str) -> bool {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    if t.is_empty() || !t.contains('-') {
        return false;
    }
    t.split('|').all(|c| { let c = c.trim(); let c = c.strip_prefix(':').unwrap_or(c); let c = c.strip_suffix(':').unwrap_or(c); !c.is_empty() && c.chars().all(|x| x == '-') })
}

fn split_cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    for ch in t.chars() {
        if esc {
            if ch != '|' {
                cur.push('\\');
            }
            cur.push(ch);
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else if ch == '|' {
            cells.push(cur.trim().to_owned());
            cur = String::new();
        } else {
            cur.push(ch);
        }
    }
    cells.push(cur.trim().to_owned());
    cells
}

fn leading_spaces(line: &str) -> usize {
    let mut n = 0;
    for ch in line.chars() {
        match ch {
            ' ' => n += 1,
            '\t' => n += 4,
            _ => break,
        }
    }
    n
}

/// `(indent, marker width including the following space, ordered, start)`.
fn list_marker(line: &str) -> Option<(usize, usize, bool, u64)> {
    let indent = leading_spaces(line);
    let rest = line.trim_start();
    let (_marker, ordered) = if rest.starts_with("- ") || rest == "-" {
        ("-", false)
    } else if rest.starts_with("* ") || rest == "*" {
        ("*", false)
    } else if rest.starts_with("+ ") || rest == "+" {
        ("+", false)
    } else {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).take(9).collect();
        if digits.is_empty() || digits.len() > 9 {
            return None;
        }
        let after = &rest[digits.len()..];
        if !(after.starts_with(". ") || after.starts_with(") ") || after == "." || after == ")") {
            return None;
        }
        let m = if after.starts_with('.') { "." } else { ")" };
        (m, true)
    };
    let marker_len = if ordered { rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')').len() } else { 1 };
    let consumed = line.len() - line.trim_start().len() + marker_len;
    let after = &line[consumed..];
    let spaces = after.chars().take_while(|c| *c == ' ').count();
    let width = consumed - indent + if after.is_empty() { 0 } else { spaces.max(1) };
    let start = if ordered { line.trim_start().chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(1) } else { 1 };
    Some((indent, width, ordered, start))
}

// ---- inline -----------------------------------------------------------------

pub fn inlines(s: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    inline_into(s, &mut out, 0);
    merge_text(out)
}

fn inline_into(s: &str, out: &mut Vec<Inline>, depth: usize) {
    if depth > 8 {
        out.push(Inline::Text(s.to_owned()));
        return;
    }
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut plain = String::new();
    while i < b.len() {
        let c = b[i];
        match c {
            '\\' if i + 1 < b.len() && b[i + 1].is_ascii_punctuation() => {
                plain.push(b[i + 1]);
                i += 2;
            }
            '\\' if i + 1 == b.len() => {
                out.push(Inline::Text(plain.clone()));
                plain.clear();
                out.push(Inline::Break);
                i += 1;
            }
            '`' => {
                let n = b[i..].iter().take_while(|x| **x == '`').count();
                match find_run(&b, i + n, '`', n) {
                    Some(end) => {
                        flush(&mut plain, out);
                        let inner: String = b[i + n..end].iter().collect();
                        out.push(Inline::Code(unpad(&inner)));
                        i = end + n;
                    }
                    None => {
                        plain.push_str(&"`".repeat(n));
                        i += n;
                    }
                }
            }
            '*' | '_' => {
                let double = i + 1 < b.len() && b[i + 1] == c;
                // Underscores inside a word are literal.
                if c == '_' && i > 0 && b[i - 1].is_alphanumeric() {
                    plain.push(c);
                    i += 1;
                    continue;
                }
                let run = if double { 2 } else { 1 };
                let closer: Vec<char> = b[i + run..].to_vec();
                if let Some(rel) = find_emph_close(&closer, c, run) {
                    flush(&mut plain, out);
                    let inner: String = closer[..rel].iter().collect();
                    let mut kids = Vec::new();
                    inline_into(&inner, &mut kids, depth + 1);
                    out.push(if run == 2 { Inline::Bold(merge_text(kids)) } else { Inline::Italic(merge_text(kids)) });
                    i += run + rel + run;
                } else {
                    plain.push(c);
                    i += 1;
                }
            }
            '[' => {
                match find_bracket(&b, i, '[', ']') {
                    Some(close) if b.get(close + 1) == Some(&'(') => {
                        let end = find_bracket(&b, close + 1, '(', ')');
                        match end {
                            Some(e) => {
                                flush(&mut plain, out);
                                let text: String = b[i + 1..close].iter().collect();
                                let url: String = b[close + 2..e].iter().collect();
                                let mut kids = Vec::new();
                                inline_into(&text, &mut kids, depth + 1);
                                out.push(Inline::Link { text: merge_text(kids), url: url.trim().split_whitespace().next().unwrap_or("").to_owned() });
                                i = e + 1;
                            }
                            None => {
                                plain.push(c);
                                i += 1;
                            }
                        }
                    }
                    _ => {
                        plain.push(c);
                        i += 1;
                    }
                }
            }
            'h' | 'H' if b[i..].len() > 8 && (b[i..].iter().collect::<String>().starts_with("http://") || b[i..].iter().collect::<String>().starts_with("https://")) => {
                let url: Vec<char> = b[i..].iter().take_while(|x| !x.is_whitespace() && !"()<>\"".contains(**x)).cloned().collect();
                if url.len() > 8 && url.contains(&'.') {
                    flush(&mut plain, out);
                    let u: String = url.iter().collect();
                    out.push(Inline::Link { text: vec![Inline::Text(u.clone())], url: u });
                    i += url.len();
                } else {
                    plain.push(c);
                    i += 1;
                }
            }
            _ => {
                plain.push(c);
                i += 1;
            }
        }
    }
    flush(&mut plain, out);
}

fn flush(plain: &mut String, out: &mut Vec<Inline>) {
    if !plain.is_empty() {
        out.push(Inline::Text(std::mem::take(plain)));
    }
}

fn find_run(b: &[char], from: usize, c: char, n: usize) -> Option<usize> {
    let mut i = from;
    while i < b.len() {
        if b[i] == c {
            let k = b[i..].iter().take_while(|x| **x == c).count();
            if k == n {
                return Some(i);
            }
            i += k;
        } else {
            i += 1;
        }
    }
    None
}

/// Where a closing run of `c` (length `run`) starts, skipping runs of the other length
/// and anything in inline code; `None` when there is none.
fn find_emph_close(b: &[char], c: char, run: usize) -> Option<usize> {
    let mut i = 0;
    while i < b.len() {
        if b[i] == '`' {
            let n = b[i..].iter().take_while(|x| **x == '`').count();
            i += n;
            continue;
        }
        if b[i] == '\\' {
            i += 2;
            continue;
        }
        if b[i] == c {
            let n = b[i..].iter().take_while(|x| **x == c).count();
            if n >= run && i > 0 && b[i - 1] != ' ' {
                return Some(i);
            }
            i += n;
            continue;
        }
        i += 1;
    }
    None
}

fn find_bracket(b: &[char], open: usize, o: char, cl: char) -> Option<usize> {
    let mut depth = 0;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            x if x == o => depth += 1,
            x if x == cl => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            '\\' => i += 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Code spans: one space on both sides is stripped (CommonMark), nothing else.
fn unpad(s: &str) -> String {
    if s.len() >= 2 && s.starts_with(' ') && s.ends_with(' ') && s.trim() != "" {
        s[1..s.len() - 1].to_owned()
    } else {
        s.to_owned()
    }
}

fn merge_text(v: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    for x in v {
        if let Inline::Text(s) = &x {
            if let Some(Inline::Text(prev)) = out.last_mut() {
                prev.push_str(s);
                continue;
            }
        }
        out.push(x);
    }
    out
}

/// Whether a table cell's content is code or a number and so is set in monospace: a cell
/// made only of code spans, a number (a sign, digits, separators, a unit or a percent), a
/// hexadecimal value, a path, or an identifier with an underscore in it. Prose stays in the
/// text face, whatever punctuation it carries.
pub fn cell_mono(cell: &[Inline]) -> bool {
    let text = plain(cell);
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    let leaves: Vec<&Inline> = {
        let mut v = Vec::new();
        fn leaves<'a>(inl: &'a [Inline], out: &mut Vec<&'a Inline>) {
            for x in inl {
                match x {
                    Inline::Bold(k) | Inline::Italic(k) => leaves(k, out),
                    Inline::Link { text: k, .. } => leaves(k, out),
                    other => out.push(other),
                }
            }
        }
        leaves(cell, &mut v);
        v
    };
    let all_code = leaves.iter().all(|x| matches!(x, Inline::Code(_)));
    all_code || number_like(t) || hex_like(t) || path_like(t) || identifier_like(t)
}

/// `12`, `-3.5`, `1,200`, `96%`, `1.2M`, `12k`.
fn number_like(t: &str) -> bool {
    let body = t.strip_prefix(['-', '+']).unwrap_or(t);
    let body = body.strip_suffix('%').unwrap_or(body);
    let body = body.strip_suffix(['k', 'K', 'm', 'M', 'b', 'B']).unwrap_or(body);
    if body.is_empty() {
        return false;
    }
    let mut dots = 0;
    body.chars().all(|c| match c {
        '0'..='9' => true,
        ',' => true,
        '.' => {
            dots += 1;
            dots <= 1
        }
        _ => false,
    }) && body.chars().any(|c| c.is_ascii_digit())
}

fn hex_like(t: &str) -> bool {
    let h = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"));
    h.is_some_and(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()))
}

/// `src/ui/rail.rs`, `a/b`: words with slashes and no spaces.
fn path_like(t: &str) -> bool {
    t.contains('/') && !t.contains(' ') && !t.starts_with('/') && !t.ends_with('/')
}

/// `railgrip_width`, `clamp_rail_width`: one word with an underscore (camelCase stays prose).
fn identifier_like(t: &str) -> bool {
    t.contains('_') && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A table back as Markdown: the header row, a separator row, then the rows, every cell with
/// its inline spans as they were written (code, emphasis, links) and a pipe inside a cell
/// escaped. This is what the table's Copy control puts on the clipboard.
pub fn table_markdown(rows: &[Vec<Vec<Inline>>]) -> String {
    let mut out = String::new();
    for (r, cells) in rows.iter().enumerate() {
        if r == 1 {
            let seps: Vec<String> = cells.iter().map(|_| "---".to_owned()).collect();
            out.push_str(&row_markdown(&seps));
        }
        // A hard break cannot live in a table row: it becomes a space.
        let texts: Vec<String> = cells.iter().map(|c| inline_markdown(c).replace('\n', " ").replace('|', "\\|")).collect();
        out.push_str(&row_markdown(&texts));
    }
    out
}

fn row_markdown(cells: &[String]) -> String {
    let mut s = String::from("|");
    for c in cells {
        s.push(' ');
        s.push_str(c);
        s.push_str(" |");
    }
    s.push('\n');
    s
}

/// Inline spans as Markdown source.
fn inline_markdown(inl: &[Inline]) -> String {
    let mut s = String::new();
    for x in inl {
        match x {
            Inline::Text(t) => s.push_str(t),
            Inline::Code(t) => {
                s.push('`');
                s.push_str(t);
                s.push('`');
            }
            Inline::Bold(k) => {
                s.push_str("**");
                s.push_str(&inline_markdown(k));
                s.push_str("**");
            }
            Inline::Italic(k) => {
                s.push('*');
                s.push_str(&inline_markdown(k));
                s.push('*');
            }
            Inline::Link { text: k, url } => {
                s.push('[');
                s.push_str(&inline_markdown(k));
                s.push_str("](");
                s.push_str(url);
                s.push(')');
            }
            Inline::Break => s.push_str("  \n"),
        }
    }
    s
}

/// The text of inline spans as one string (what a screen reader or a copy gets).
pub fn plain(inl: &[Inline]) -> String {
    let mut s = String::new();
    for x in inl {
        match x {
            Inline::Text(t) => s.push_str(t),
            Inline::Code(t) => s.push_str(t),
            Inline::Bold(k) | Inline::Italic(k) => s.push_str(&plain(k)),
            Inline::Link { text, .. } => s.push_str(&plain(text)),
            Inline::Break => s.push('\n'),
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Vec<Inline> {
        vec![Inline::Text(s.into())]
    }

    #[test]
    fn headings_levels_and_lookalikes() {
        let b = parse("# One\n## Two\n###### Six\n####### Seven\n#No space\n### Trailing ###\n");
        assert_eq!(b[0], Block::Heading(1, text("One")));
        assert_eq!(b[1], Block::Heading(2, text("Two")));
        assert_eq!(b[2], Block::Heading(6, text("Six")));
        assert_eq!(b[3], Block::Paragraph(text("####### Seven #No space")), "seven hashes or no space: text, in one paragraph");
        assert_eq!(b[4], Block::Heading(3, text("Trailing")));
    }

    #[test]
    fn lists_bulleted_numbered_nested_and_continued() {
        let b = parse("- one\n- two\n  more of two\n  - nested\n    - deeper\n* star\n+ plus\n\n1. first\n2) second\n5. five\n");
        let Block::List { ordered, start, items } = &b[0] else { panic!("{:?}", b[0]) };
        assert!(!ordered && *start == 1 && items.len() == 4, "{:?} {} {}", ordered, items.len(), start);
        assert_eq!(items[0], vec![Block::Paragraph(text("one"))]);
        assert_eq!(items[1][0], Block::Paragraph(text("two more of two")), "an indented line continues the item");
        assert_eq!(items[1][1], Block::List { ordered: false, start: 1, items: vec![vec![Block::Paragraph(text("nested")), Block::List { ordered: false, start: 1, items: vec![vec![Block::Paragraph(text("deeper"))]] }]] }, "two levels of nesting");
        assert_eq!(items[2], vec![Block::Paragraph(text("star"))]);
        assert_eq!(items[3], vec![Block::Paragraph(text("plus"))]);
        let Block::List { ordered, start, items } = &b[1] else { panic!("{:?}", b[1]) };
        assert!(*ordered && *start == 1 && items.len() == 3);
        assert_eq!(items[1], vec![Block::Paragraph(text("second"))], ") closes a number");
        assert_eq!(items[2], vec![Block::Paragraph(text("five"))]);
        // Loose item: a blank line, then an indented paragraph, stays in the item.
        let b = parse("- a\n\n  para two\n\nafter");
        let Block::List { items, .. } = &b[0] else { panic!() };
        assert_eq!(items[0].len(), 2, "{:?}", items[0]);
        assert_eq!(b[1], Block::Paragraph(text("after")));
        // Tab indentation.
        let b = parse("- a\n\t- b\n");
        let Block::List { items, .. } = &b[0] else { panic!() };
        assert_eq!(items[0].len(), 2);
    }

    #[test]
    fn fenced_code_lang_closing_and_unclosed() {
        let b = parse("```rust\nfn main() {}\n  indented\n```\n```no close\nx\n");
        assert_eq!(b[0], Block::Code { lang: Some("rust".into()), text: "fn main() {}\n  indented".into() });
        assert_eq!(b[1], Block::Code { lang: Some("no".into()), text: "x".into() }, "an unclosed fence runs to the end; the info string's first word is the language");
        let b = parse("~~~\n```\n~~~\n\n````\n```\n````");
        assert_eq!(b[0], Block::Code { lang: None, text: "```".into() });
        assert_eq!(b[1], Block::Code { lang: None, text: "```".into() }, "a longer fence holds a shorter one");
    }

    #[test]
    fn inline_code_bold_italic_links_and_breaks() {
        let b = parse("Use `railgrip::drag` and **bold** and *it* and _under_ and [the design](https://x.y/z \"title\") at https://example.com/a?b=1 now.\n");
        let Block::Paragraph(p) = &b[0] else { panic!() };
        assert_eq!(p, &vec![
            Inline::Text("Use ".into()), Inline::Code("railgrip::drag".into()), Inline::Text(" and ".into()),
            Inline::Bold(text("bold")), Inline::Text(" and ".into()), Inline::Italic(text("it")), Inline::Text(" and ".into()), Inline::Italic(text("under")),
            Inline::Text(" and ".into()), Inline::Link { text: text("the design"), url: "https://x.y/z".into() }, Inline::Text(" at ".into()),
            Inline::Link { text: text("https://example.com/a?b=1"), url: "https://example.com/a?b=1".into() }, Inline::Text(" now.".into()),
        ]);
        // Hard breaks: two trailing spaces or a backslash; soft breaks are spaces.
        let Block::Paragraph(p) = &parse("a  \nb\\\nc\nd")[0] else { panic!() };
        assert_eq!(p, &vec![Inline::Text("a".into()), Inline::Break, Inline::Text("b".into()), Inline::Break, Inline::Text("c d".into())]);
        // Escapes and nested spans; double backticks holding a backtick; code is not parsed.
        let Block::Paragraph(p) = &parse("\\*not it\\* and **bold *both* ``a`b`` `*x*`**")[0] else { panic!("{:?}", parse("x")[0]) };
        assert_eq!(p[0], Inline::Text("*not it* and ".into()));
        assert_eq!(p[1], Inline::Bold(vec![Inline::Text("bold ".into()), Inline::Italic(text("both")), Inline::Text(" ".into()), Inline::Code("a`b".into()), Inline::Text(" ".into()), Inline::Code("*x*".into())]), "{:?}", p);
    }

    #[test]
    fn malformed_input_stays_as_text() {
        let Block::Paragraph(p) = &parse("a * b and ** c and ` d and [e](f and ]( and snake_case_name")[0] else { panic!() };
        assert_eq!(plain(p), "a * b and ** c and ` d and [e](f and ]( and snake_case_name");
        assert_eq!(p.iter().filter(|x| !matches!(x, Inline::Text(_))).count(), 0, "no stray emphasis: {:?}", p);
        let Block::Paragraph(p) = &parse("**unclosed bold *and*[unclosed](https://x.y")[0] else { panic!() };
        assert_eq!(plain(p).matches('*').count(), 2, "the markers that are not emphasis are kept: {}", plain(p));
        assert!(plain(p).starts_with("*unclosed bold") && plain(p).ends_with("[unclosed](https://x.y"), "{}", plain(p));
        // An empty document and only whitespace.
        assert!(parse("").is_empty() && parse("  \n\n \n").is_empty());
        // Every character survives the round trip.
        for md in ["# h\n- a\n  - b\n\n```rs\nx\n```\n> q\n\n| a | b |\n|---|:-:|\n| 1 | 2 |\n\n***", "a *b* [c](d) `e` f\\*g"] {
            let got: String = parse(md).iter().map(plain_block).collect();
            // Every word of the text (not of URLs, which are link targets) survives.
            for word in md.split_whitespace() {
                let w: String = word.chars().filter(|c| c.is_alphanumeric()).collect();
                if w.is_empty() || word.starts_with("http") || w == "rs" || word.contains("](") {
                    continue;
                }
                let got_plain: String = got.chars().filter(|c| c.is_alphanumeric()).collect();
                assert!(got_plain.contains(&w), "{w:?} dropped from {md:?}: {got:?}");
            }
        }
    }

    fn plain_block(b: &Block) -> String {
        match b {
            Block::Paragraph(i) | Block::Heading(_, i) => plain(i),
            Block::List { items, .. } => items.iter().map(|it| it.iter().map(plain_block).collect::<String>()).collect(),
            Block::Code { text, .. } => text.clone(),
            Block::Quote(bs) => bs.iter().map(plain_block).collect(),
            Block::Rule => String::new(),
            Block::Table { rows } => rows.iter().flatten().map(|cell| plain(cell)).collect(),
        }
    }

    #[test]
    fn quotes_rules_and_tables() {
        let b = parse("> quoted\n> **bold** quote\nlazy line\n\n---\n\n| Part | Where |\n|---|:---:|\n| grip | `railgrip.rs` \\| x |\n| short |\n\nnot | a | table |");
        assert_eq!(b[0], Block::Quote(vec![Block::Paragraph(vec![Inline::Text("quoted ".into()), Inline::Bold(text("bold")), Inline::Text(" quote lazy line".into())])]));
        assert_eq!(b[1], Block::Rule);
        let Block::Table { rows } = &b[2] else { panic!("{:?}", b[2]) };
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][1], text("Where"));
        assert_eq!(rows[1][1], vec![Inline::Code("railgrip.rs".into()), Inline::Text(" | x".into())], "an escaped pipe is a character");
        assert_eq!(rows[2], vec![text("short"), vec![]], "a short row is padded");
        assert_eq!(b[3], Block::Paragraph(text("not | a | table |")), "no separator: not a table, the pipes are characters");
        assert_eq!(parse("***\n___\n- - -"), vec![Block::Rule, Block::Rule, Block::Rule], "{:?}", parse("***\n___\n- - -"));
    }

    #[test]
    fn code_and_number_cells_are_monospace_and_prose_is_not() {
        let cells = [
            ("`railgrip.rs`", true, "a code span"),
            ("**`a`**", true, "a code span under emphasis"),
            ("**`a`** and `b`", false, "code spans inside a sentence are prose"),
            ("12", true, "a number"),
            ("-3.5", true, "a signed decimal"),
            ("1,200", true, "thousands"),
            ("96%", true, "a percent"),
            ("1.2M", true, "a unit"),
            ("21.0k", true, "a lowercase unit"),
            ("0x1f", true, "hexadecimal"),
            ("src/ui/rail.rs", true, "a path"),
            ("clamp_rail_width", true, "an identifier"),
            ("Where", false, "a word"),
            ("Q3 (draft)", false, "prose with parentheses"),
            ("", false, "nothing"),
            ("3 parts", false, "a number in a sentence"),
            ("1.2.3", false, "two dots: not a number"),
            ("camelCase", false, "camel case stays prose"),
            ("a / b", false, "slashes with spaces are prose"),
        ];
        for (md, mono, why) in cells {
            assert_eq!(cell_mono(&inlines(md)), mono, "{why}: {md:?}");
        }
    }

    /// The cache of a transcript: one parse per text, whatever asks for it how often.
    #[test]
    fn a_text_is_parsed_once_however_often_a_frame_asks_for_it() {
        let mut cache = Cache::default();
        let text = "# A heading\n\nA paragraph with **bold** and a [link](https://example.org).\n\n```rs\nfn main() {}\n```";
        let first = cache.blocks(text);
        assert_eq!(cache.parses(), 1);
        for _ in 0..30 {
            assert_eq!(*cache.blocks(text), *first, "the same tree every frame");
        }
        assert_eq!(cache.parses(), 1, "thirty frames of one message parsed it once");
        // Another text (a streamed delta) is one parse, and the text before it is not lost.
        let streamed = format!("{text}\n\nAnd one more line.");
        let second = cache.blocks(&streamed);
        assert_eq!(cache.parses(), 2);
        assert_ne!(*first, *second, "the tree follows the text");
        assert_eq!(*cache.blocks(text), *first);
        assert_eq!(cache.parses(), 2, "the first text is still kept");
        // Two texts of the same length are told apart (the hash and the length, not the length alone).
        assert_ne!(text_hash("abc"), text_hash("abd"));
        cache.blocks("abc");
        cache.blocks("abd");
        assert_eq!(cache.parses(), 4, "a different text of the same length is parsed, not taken from the cache");
    }

    /// A long answer grows the cache by one text per change of it (every chunk makes a new
    /// text and the one before it is never asked for again), so the cache is bounded and the
    /// first texts are the ones that go.
    #[test]
    fn a_streaming_answer_does_not_grow_the_cache_without_end() {
        let mut cache = Cache::default();
        let chunks = CACHE_MAX * 3;
        for n in 0..chunks {
            cache.blocks(&format!("chunk {n} of the answer"));
        }
        assert_eq!(cache.len(), CACHE_MAX, "the cache keeps CACHE_MAX texts, not one per chunk");
        assert_eq!(cache.parses() as usize, chunks, "each new text was parsed once");
        // The oldest texts went; the newest is kept, so the frame that follows streaming re-uses it.
        let before = cache.parses();
        cache.blocks(&format!("chunk {} of the answer", chunks - 1));
        assert_eq!(cache.parses(), before, "the text streaming into now is kept");
        // A session change empties it.
        cache.clear();
        assert!(cache.is_empty());
        cache.blocks("a text");
        assert_eq!(cache.parses(), before + 1, "after the clear the text is parsed again");
    }

    /// Past `CACHE_MAX` texts the oldest go, so a conversation longer than that
    /// re-parses what fell out: the same cost as before the cache, and never a wrong tree.
    #[test]
    fn a_transcript_past_the_cap_re_parses_what_fell_out_rather_than_drawing_it_wrong() {
        let mut cache = Cache::default();
        let texts: Vec<String> = (0..(CACHE_MAX + 8)).map(|n| format!("message {n}, with a word or two in it")).collect();
        for text in &texts {
            cache.blocks(text);
        }
        assert_eq!(cache.len(), CACHE_MAX);
        let parsed = cache.parses();
        let last = texts.last().unwrap();
        cache.blocks(last);
        assert_eq!(cache.parses(), parsed, "the newest text is still kept");
        let first = texts.first().unwrap();
        let blocks = cache.blocks(first);
        assert_eq!(cache.parses(), parsed + 1, "the oldest fell out and is parsed again");
        assert_eq!(*blocks, crate::markdown::parse(first), "…and it is that text's tree, not another's");
    }

    #[test]
    fn a_table_goes_back_to_markdown() {
        let b = parse("| Part | Count | Note |\n|---|:---:|---|\n| `railgrip.rs` | 12 | **wide** and *narrow* [design](https://x.y/d) a \\| b |\n| short |\n");
        let Block::Table { rows } = &b[0] else { panic!() };
        assert_eq!(
            table_markdown(rows),
            "| Part | Count | Note |\n| --- | --- | --- |\n| `railgrip.rs` | 12 | **wide** and *narrow* [design](https://x.y/d) a \\| b |\n| short |  |  |\n",
            "the spans as they were written, a pipe in a cell escaped, a short row padded"
        );
        // The copy round-trips through the parser into the same cells.
        let back = parse(&table_markdown(rows));
        assert_eq!(back, vec![Block::Table { rows: rows.clone() }], "{back:?}");
    }
}
