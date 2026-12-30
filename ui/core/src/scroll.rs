//! Whether the chat list follows new content, as a plain rule: it follows while the reader
//! is at (or within a few lines of) the bottom and stays put once they scrolled up. Also the
//! person-message picker for jumping between the turns the reader started.

use crate::state::ChatItem;

/// Within this many rows of the bottom counts as "at the bottom".
pub const TOLERANCE_LINES: f32 = 4.0;

/// Which way a wheel or trackpad scroll moved the content, in pixels per tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollIntent {
    /// Towards older messages.
    Up,
    /// Towards newer messages.
    Down,
    /// Nothing worth acting on.
    None,
}

pub fn scroll_intent(delta_y: f32) -> ScrollIntent {
    if delta_y > 0.5 {
        ScrollIntent::Up
    } else if delta_y < -0.5 {
        ScrollIntent::Down
    } else {
        ScrollIntent::None
    }
}

/// `distance_from_bottom` is how many pixels of content lie below the viewport (0 when
/// scrolled to the end, also when everything fits on screen).
pub fn should_follow(distance_from_bottom: f32, line_height: f32) -> bool {
    distance_from_bottom.max(0.0) <= line_height.max(1.0) * TOLERANCE_LINES
}

/// What the list does this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMove {
    /// Stay where the reader put it.
    Stay,
    /// Jump to the newest content.
    ToBottom,
}

/// The follow state of one chat list between frames.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Follow {
    /// New content pulls the list to the bottom.
    pub following: bool,
    /// Content arrived while the reader was away from the bottom.
    pub unseen: bool,
}

impl Follow {
    /// The reader scrolled. Scrolling up always lets go; scrolling down picks the bottom
    /// up again only once the reader is near it (`distance_from_bottom` after the scroll).
    pub fn on_user_scroll(&mut self, intent: ScrollIntent, distance_from_bottom: f32, line_height: f32) {
        match intent {
            ScrollIntent::Up => self.following = false,
            ScrollIntent::Down => {
                if should_follow(distance_from_bottom, line_height) {
                    self.following = true;
                    self.unseen = false;
                }
            }
            ScrollIntent::None => {}
        }
    }

    /// New content arrived. While following, the list goes to the bottom; otherwise it
    /// stays and the reader is told there is something new.
    pub fn on_new_content(&mut self) -> ListMove {
        if self.following {
            self.unseen = false;
            ListMove::ToBottom
        } else {
            self.unseen = true;
            ListMove::Stay
        }
    }

    /// A frame without new content: the reader may have scrolled by other means (keyboard,
    /// a drag). Where they are decides, but only when the content is settled; a frame that
    /// grew since the last one says nothing about the reader's intent.
    pub fn on_settled_frame(&mut self, distance_from_bottom: f32, line_height: f32) {
        if should_follow(distance_from_bottom, line_height) {
            self.following = true;
            self.unseen = false;
        } else {
            self.following = false;
        }
    }

    /// The reader asked to see the newest content.
    pub fn jump_to_bottom(&mut self) -> ListMove {
        self.following = true;
        self.unseen = false;
        ListMove::ToBottom
    }

    /// The reader sent a message: their own words come into view whatever they were reading.
    pub fn on_own_message(&mut self) -> ListMove {
        self.jump_to_bottom()
    }
}

/// Which person message a jump looks for: older (up) or newer (down).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageJump {
    Previous,
    Next,
}

/// The person message a jump from `row` lands on. From inside an answer, Previous first
/// finds the person message that started that answer (not the one before it); from a person
/// message it finds the previous one. Next always looks after the current row. Neither
/// direction wraps: at either end there is no target and the reader stays.
pub fn person_message(items: &[ChatItem], row: usize, jump: MessageJump) -> Option<usize> {
    let current = items.get(row)?;
    let is_user = |i: usize| matches!(items.get(i), Some(ChatItem::User { .. }));
    match jump {
        MessageJump::Previous => {
            let through = if matches!(current, ChatItem::User { .. }) { row } else { row + 1 };
            (0..through).rev().find(|&i| is_user(i))
        }
        MessageJump::Next => (row + 1..items.len()).find(|&i| is_user(i)),
    }
}

/// How far one arrow key moves a reader, in pixels.
pub const READER_LINE: f32 = 40.0;
/// How much of the previous page a Page Up/Down leaves on screen, in pixels.
pub const READER_PAGE_KEEP: f32 = 40.0;
/// The page a Page Up/Down moves before the reader has been laid out, in pixels.
pub const READER_PAGE_FALLBACK: f32 = 600.0;

/// The reader's keyboard moves: it scrolls with the arrows, Page Up/Down, Home and End.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderKey {
    LineUp,
    LineDown,
    PageUp,
    PageDown,
    Top,
    End,
}

/// Where a reader's content sits after a key, as the offset GPUI holds it (0 at the top,
/// negative once scrolled down). `offset` is the current one, `max` how far the content can
/// scroll (0 when it all fits), `page` the viewport's height; the result never leaves
/// `-max..=0`, so the reader stops at the top and the end.
pub fn reader_offset(offset: f32, max: f32, page: f32, key: ReaderKey) -> f32 {
    let max = max.max(0.0);
    let at = (-offset).clamp(0.0, max);
    let page = if page > 0.0 { (page - READER_PAGE_KEEP).max(READER_LINE) } else { READER_PAGE_FALLBACK };
    let to = match key {
        ReaderKey::LineUp => at - READER_LINE,
        ReaderKey::LineDown => at + READER_LINE,
        ReaderKey::PageUp => at - page,
        ReaderKey::PageDown => at + page,
        ReaderKey::Top => 0.0,
        ReaderKey::End => max,
    };
    -to.clamp(0.0, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LH: f32 = 20.0;

    fn user() -> ChatItem {
        ChatItem::User { id: None, at: String::new(), text: String::new(), attachments: Vec::new(), steered: false, delivery: None, sent_after: 0 }
    }

    fn assistant() -> ChatItem {
        ChatItem::Assistant { id: None, at: String::new(), parts: Vec::new(), status: None, usage: None, turns: None, live: false, meter: None }
    }

    #[test]
    fn person_messages_jump_from_the_first_and_through_a_long_answer() {
        let items = [user(), assistant(), user(), assistant()];
        assert_eq!(person_message(&items, 0, MessageJump::Previous), None, "no person message above the first");
        assert_eq!(person_message(&items, 0, MessageJump::Next), Some(2));
        // Halfway down the long first answer: one press lands on the message that started it.
        assert_eq!(person_message(&items, 1, MessageJump::Previous), Some(0));
        assert_eq!(person_message(&items, 1, MessageJump::Next), Some(2));
        assert_eq!(person_message(&items, 2, MessageJump::Previous), Some(0), "on a person message, Previous crosses to the earlier one");
    }

    #[test]
    fn person_messages_do_not_wrap_at_the_last_turn() {
        let items = [user(), assistant(), user(), assistant()];
        assert_eq!(person_message(&items, 2, MessageJump::Next), None, "the last person message, even with its answer after it");
        assert_eq!(person_message(&items, 3, MessageJump::Next), None);
        assert_eq!(person_message(&items, 3, MessageJump::Previous), Some(2));
        assert!(person_message(&[], 0, MessageJump::Next).is_none());
    }

    #[test]
    fn an_answer_with_no_person_message_above_has_only_a_downward_jump() {
        let items = [assistant(), user(), assistant()];
        assert_eq!(person_message(&items, 0, MessageJump::Previous), None);
        assert_eq!(person_message(&items, 0, MessageJump::Next), Some(1));
        assert_eq!(person_message(&items, 1, MessageJump::Previous), None, "the person message itself is not a jump upward");
    }

    #[test]
    fn near_the_bottom_counts_as_the_bottom() {
        assert!(should_follow(0.0, LH));
        assert!(should_follow(60.0, LH));
        assert!(should_follow(80.0, LH));
        assert!(!should_follow(81.0, LH));
        // A negative distance means everything fits: that is the bottom too.
        assert!(should_follow(-5.0, LH));
    }

    #[test]
    fn scroll_direction_from_a_wheel_delta() {
        assert_eq!(scroll_intent(3.0), ScrollIntent::Up);
        assert_eq!(scroll_intent(-3.0), ScrollIntent::Down);
        assert_eq!(scroll_intent(0.0), ScrollIntent::None);
        assert_eq!(scroll_intent(0.2), ScrollIntent::None);
    }

    #[test]
    fn follows_while_at_the_bottom_then_lets_go_on_scroll_up() {
        let mut f = Follow::default();
        f.on_settled_frame(0.0, LH);
        assert!(f.following);
        assert_eq!(f.on_new_content(), ListMove::ToBottom);

        f.on_user_scroll(ScrollIntent::Up, 500.0, LH);
        assert!(!f.following);
        assert_eq!(f.on_new_content(), ListMove::Stay);
        assert_eq!(f.on_new_content(), ListMove::Stay);
        assert!(f.unseen, "the reader is told about the new messages");

        // Scrolling down but not yet near the bottom keeps the reader free.
        f.on_user_scroll(ScrollIntent::Down, 300.0, LH);
        assert!(!f.following);
        assert!(f.unseen);
        // Near the bottom again: following resumes and the hint goes.
        f.on_user_scroll(ScrollIntent::Down, 40.0, LH);
        assert!(f.following);
        assert!(!f.unseen);
        assert_eq!(f.on_new_content(), ListMove::ToBottom);
    }

    #[test]
    fn a_settled_frame_reads_the_readers_position() {
        let mut f = Follow::default();
        f.on_settled_frame(900.0, LH);
        assert!(!f.following);
        f.on_settled_frame(10.0, LH);
        assert!(f.following);
    }

    #[test]
    fn the_reader_keys_move_by_a_line_a_page_and_to_the_ends() {
        // 20 px from the top, 400 px of content below the fold, a 600 px viewport.
        let (offset, max, page) = (-20.0, 400.0, 600.0);
        assert_eq!(reader_offset(offset, max, page, ReaderKey::LineDown), -(20.0 + READER_LINE));
        assert_eq!(reader_offset(offset, max, page, ReaderKey::LineUp), 0.0, "it stops at the top");
        assert_eq!(reader_offset(offset, max, page, ReaderKey::PageDown), -max, "a page reaches the end of less than a page's content");
        assert_eq!(reader_offset(offset, max, page, ReaderKey::PageUp), 0.0);
        assert_eq!(reader_offset(offset, max, page, ReaderKey::End), -max, "End goes to the last line");
        // The same page on longer content moves exactly a viewport less the overlap.
        assert_eq!(reader_offset(offset, 4000.0, page, ReaderKey::PageDown), -(20.0 + 600.0 - READER_PAGE_KEEP));
        assert_eq!(reader_offset(-350.0, max, page, ReaderKey::End), -max);
        assert_eq!(reader_offset(-350.0, max, page, ReaderKey::PageDown), -max, "a page past the end stops at the end");
        assert_eq!(reader_offset(-350.0, max, page, ReaderKey::Top), 0.0, "Home goes back to the first line");
        // Everything fits: every key stays at the top.
        assert_eq!(reader_offset(0.0, 0.0, page, ReaderKey::PageDown), 0.0);
        // No layout yet: a page still takes the reader somewhere rather than nowhere.
        assert_eq!(reader_offset(0.0, 4000.0, 0.0, ReaderKey::PageDown), -READER_PAGE_FALLBACK);
    }

    #[test]
    fn jump_and_own_messages_go_to_the_bottom() {
        let mut f = Follow { following: false, unseen: true };
        assert_eq!(f.jump_to_bottom(), ListMove::ToBottom);
        assert!(f.following && !f.unseen);
        f.following = false;
        assert_eq!(f.on_own_message(), ListMove::ToBottom);
        assert!(f.following);
    }
}
