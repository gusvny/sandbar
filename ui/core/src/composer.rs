//! The decisions of the chat composer, as plain functions: what Enter does, how tall the
//! field grows, and how text wraps at a width. The view (GPUI) measures; these decide.

/// What a key press in the composer means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnterOutcome {
    /// Send the message.
    Send,
    /// Put a newline in the text.
    Newline,
    /// An input method is still choosing a candidate: the key belongs to it, nothing is sent.
    ConfirmComposition,
    /// Not an Enter at all.
    Ignore,
}

/// The name of a key as the platform reports it (`"enter"`, `"a"`, `"escape"`).
///
/// Enter while an input method is composing must confirm the candidate and must not send:
/// that is the user's intent and the one case where sending would be wrong and irreversible.
pub fn enter_outcome(key: &str, shift: bool, composing: bool) -> EnterOutcome {
    if key != "enter" {
        return EnterOutcome::Ignore;
    }
    if composing {
        EnterOutcome::ConfirmComposition
    } else if shift {
        EnterOutcome::Newline
    } else {
        EnterOutcome::Send
    }
}

/// What Enter (or the Send button) actually sends: the text with outer whitespace removed,
/// or nothing when it holds only whitespace. Both paths use this, so they cannot differ.
pub fn message_to_send(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Lines the field shows: it grows with its content up to `max_lines`, then scrolls inside.
pub fn visible_lines(line_count: usize, max_lines: usize) -> usize {
    line_count.max(1).min(max_lines.max(1))
}

/// The field's text height in pixels.
pub fn composer_height(line_count: usize, max_lines: usize, line_height: f32) -> f32 {
    visible_lines(line_count, max_lines) as f32 * line_height
}

/// How far the text is pushed up so the cursor's row is on screen once the field is full.
/// `cursor_row` is 0-based among the text's rows.
pub fn scroll_offset(cursor_row: usize, line_count: usize, max_lines: usize, line_height: f32) -> f32 {
    let visible = visible_lines(line_count, max_lines);
    if cursor_row + 1 > visible {
        ((cursor_row + 1 - visible) as f32) * line_height
    } else {
        0.0
    }
}

/// Count rows at a width: hard newlines plus soft wraps. `width` measures a string in
/// pixels. Greedy wrap at spaces; a word wider than the row breaks at character boundaries.
/// Lines that hold only a newline count as a row too.
pub fn wrapped_rows(text: &str, wrap_width: f32, width: &mut dyn FnMut(&str) -> f32) -> usize {
    let mut rows = 0usize;
    for para in text.split('\n') {
        rows += paragraph_rows(para, wrap_width, width);
    }
    rows.max(1)
}

fn paragraph_rows(para: &str, wrap_width: f32, width: &mut dyn FnMut(&str) -> f32) -> usize {
    if para.is_empty() {
        return 1;
    }
    let mut rows = 1usize;
    let mut line = String::new();
    for word in para.split(' ') {
        if !line.is_empty() && width(&format!("{line} {word}")) > wrap_width {
            rows += 1;
            line.clear();
        }
        // Fill the rest of the word, breaking it by characters when it is wider than a row.
        if !line.is_empty() {
            line.push(' ');
        }
        let mut rest = word;
        loop {
            if width(&format!("{line}{rest}")) <= wrap_width {
                line.push_str(rest);
                break;
            }
            let mut take = 0;
            for (i, ch) in rest.char_indices() {
                if width(&format!("{line}{}", &rest[..i + ch.len_utf8()])) <= wrap_width {
                    take = i + ch.len_utf8();
                } else {
                    break;
                }
            }
            if take == 0 && line.is_empty() {
                // One character is wider than the row: it goes on a row of its own.
                take = rest.chars().next().map(char::len_utf8).unwrap_or(1);
            }
            if take > 0 {
                line.push_str(&rest[..take]);
                rest = &rest[take..];
            }
            // The row is full; the rest continues on a new one.
            rows += 1;
            line.clear();
            if rest.is_empty() {
                break;
            }
        }
    }
    rows
}

/// What the Chat tab shows, from the session state alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatMode {
    /// No session: one sentence and a New session button, no composer.
    Empty,
    /// An open session: the conversation and the composer.
    Conversation,
    /// An ended session: the conversation stays readable, the composer is gone and the
    /// empty state's sentence and button come back under it.
    Ended,
}

pub fn chat_mode(chat: &crate::state::ChatState) -> ChatMode {
    match chat.session_id.as_deref() {
        None => ChatMode::Empty,
        Some(_) if chat.ended => ChatMode::Ended,
        Some(_) => ChatMode::Conversation,
    }
}

/// Text from the clipboard: a composer keeps its line breaks, a single-line field gets
/// spaces (and carriage returns are dropped in both).
pub fn pasted_text(text: &str, multiline: bool) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "");
    if multiline { text } else { text.replace('\n', " ") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn chat_modes() {
        use super::*;
        use crate::state::ChatState;
        assert_eq!(chat_mode(&ChatState::default()), ChatMode::Empty);
        assert_eq!(chat_mode(&ChatState { session_id: Some("s".into()), ..Default::default() }), ChatMode::Conversation);
        assert_eq!(chat_mode(&ChatState { session_id: Some("s".into()), ended: true, ..Default::default() }), ChatMode::Ended);
    }

    #[test]
    fn pasted_text_keeps_breaks_in_a_composer() {
        use super::*;
        assert_eq!(pasted_text("a\nb\nc", true), "a\nb\nc");
        assert_eq!(pasted_text("a\r\nb", true), "a\nb");
        assert_eq!(pasted_text("a\nb", false), "a b");
    }

    use super::*;

    #[test]
    fn plain_enter_sends_and_shift_enter_breaks() {
        assert_eq!(enter_outcome("enter", false, false), EnterOutcome::Send);
        assert_eq!(enter_outcome("enter", true, false), EnterOutcome::Newline);
    }

    #[test]
    fn enter_during_composition_only_confirms() {
        assert_eq!(enter_outcome("enter", false, true), EnterOutcome::ConfirmComposition);
        assert_eq!(enter_outcome("enter", true, true), EnterOutcome::ConfirmComposition);
    }

    #[test]
    fn other_keys_are_not_enter() {
        assert_eq!(enter_outcome("return", false, false), EnterOutcome::Ignore);
        assert_eq!(enter_outcome("a", false, true), EnterOutcome::Ignore);
        assert_eq!(enter_outcome("", false, false), EnterOutcome::Ignore);
    }

    #[test]
    fn the_field_grows_to_eight_lines_then_stops() {
        assert_eq!(visible_lines(0, 8), 1);
        assert_eq!(visible_lines(1, 8), 1);
        assert_eq!(visible_lines(5, 8), 5);
        assert_eq!(visible_lines(8, 8), 8);
        assert_eq!(visible_lines(40, 8), 8);
        assert_eq!(composer_height(3, 8, 22.0), 66.0);
        assert_eq!(composer_height(300, 8, 22.0), 176.0);
    }

    #[test]
    fn the_field_scrolls_once_the_cursor_leaves_the_visible_rows() {
        assert_eq!(scroll_offset(0, 12, 8, 20.0), 0.0);
        assert_eq!(scroll_offset(7, 12, 8, 20.0), 0.0);
        assert_eq!(scroll_offset(8, 12, 8, 20.0), 20.0);
        assert_eq!(scroll_offset(11, 12, 8, 20.0), 80.0);
        assert_eq!(scroll_offset(2, 3, 8, 20.0), 0.0);
    }

    #[test]
    fn enter_and_the_button_send_the_same_non_blank_text() {
        assert_eq!(message_to_send("  hello\nworld  ").as_deref(), Some("hello\nworld"));
        assert_eq!(message_to_send(" \n\t "), None, "whitespace only sends nothing");
    }

    #[test]
    fn a_soft_wrap_changes_the_height_once_for_the_same_text() {
        // Every character is 10 px wide; a row is 100 px. `last_rows` now comes from this
        // measurement at the field's width, not from the hard newlines alone.
        let mut w = |s: &str| s.chars().count() as f32 * 10.0;
        let short = "a a a a a";
        let longer = "a a a a a a";
        let short_rows = wrapped_rows(short, 100.0, &mut w);
        let long_rows = wrapped_rows(longer, 100.0, &mut w);
        assert_eq!((short_rows, long_rows), (1, 2));
        assert_eq!(composer_height(short_rows, 8, 24.0), 24.0);
        assert_eq!(composer_height(long_rows, 8, 24.0), 48.0, "the wrap adds its row before layout, not a frame later");
        assert_eq!(composer_height(wrapped_rows("x\ny", 100.0, &mut w), 8, 24.0), 48.0, "a hard newline does too");
        // The eight-row cap and scrolling still apply after many wrapped rows.
        let many = wrapped_rows(&"word ".repeat(40), 100.0, &mut w);
        assert!(many > 8);
        assert_eq!(composer_height(many, 8, 24.0), 192.0);
        assert_eq!(scroll_offset(many - 1, many, 8, 24.0), (many - 8) as f32 * 24.0);
    }

    #[test]
    fn rows_count_newlines_and_wraps() {
        // Every character is 10 px wide; a row is 100 px.
        let mut w = |s: &str| s.chars().count() as f32 * 10.0;
        assert_eq!(wrapped_rows("", 100.0, &mut w), 1);
        assert_eq!(wrapped_rows("hello", 100.0, &mut w), 1);
        assert_eq!(wrapped_rows("a\nb", 100.0, &mut w), 2);
        assert_eq!(wrapped_rows("a\n\nb", 100.0, &mut w), 3);
        // No space is lost at a wrap: the words after the break read the same.
        assert_eq!(wrapped_rows("ab cd ef gh", 60.0, &mut w), 2);
        // Five 1-char words (9 chars with the spaces) fit one row; six wrap to two.
        assert_eq!(wrapped_rows("a a a a a", 100.0, &mut w), 1);
        assert_eq!(wrapped_rows("a a a a a a", 100.0, &mut w), 2);
        // A word wider than the row breaks by character instead of overflowing.
        assert_eq!(wrapped_rows("aaaaaaaaaaaaaaaaaaaa", 100.0, &mut w), 2);
        assert_eq!(wrapped_rows("aaaaaaaaaaaaaaaaaaaa f", 100.0, &mut w), 3);
    }
}
