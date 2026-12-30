//! Copying text out of the chat: which block a shortcut takes, and the text a block
//! contributes. The clipboard is written by the view; everything here is a plain decision,
//! so the shortcuts can be tested without a window.

use crate::selection::{self, Doc, TextSelection};
use crate::state::{assistant_text, assistant_tool, ChatItem, ToolRow};

/// One piece of text a person can copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// The person's own message at this index of the list.
    User(usize),
    /// The agent's reply at this index (all its text parts, tool calls left out).
    Assistant(usize),
    /// A tool call inside the agent's message `msg` (its `tool`-th call).
    Tool { msg: usize, tool: usize, part: ToolPart },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolPart {
    /// What the collapsed row shows: the argument while it runs, the result once it ended.
    Head,
    Argument,
    Result,
}

/// What is in front of the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Chat,
    File,
    Task,
    /// A knowledge entry opened to read.
    Knowledge,
}

/// The state the shortcuts read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    pub pane: Pane,
    /// The block under the mouse, if any.
    pub hovered: Option<Block>,
    /// The block chosen with Select All, if any.
    pub selected: Option<Block>,
    /// The text selection over the conversation, if any.
    pub selection: Option<TextSelection>,
    pub task_selection: Option<TextSelection>,
}

/// Where a copy takes its text from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Block(Block),
    /// The dragged text selection, in reading order.
    Selection(TextSelection),
    /// The agent's newest reply.
    LastAssistant,
    /// The open file tab's whole content (a knowledge reader tab too).
    File,
    /// The open knowledge entry's whole body.
    KnowledgeBody,
    /// The task tab's diff, as shown.
    TaskDiff,
    TaskHeader(TextSelection),
}

/// What Select All over the chat means: the whole conversation, not one block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectAll {
    Conversation,
}

/// ⌘C with nothing selected in the composer: the dragged selection, the chosen block, else
/// the one under the mouse, else the agent's last reply; in a file or task tab, that tab's
/// whole content.
pub fn cmd_c(ask: &Ask) -> Option<Source> {
    match ask.pane {
        Pane::Chat => {
            if let Some(sel) = ask.selection.filter(|s| !s.is_empty()) {
                return Some(Source::Selection(sel));
            }
            ask.selected.or(ask.hovered).map(Source::Block).or(Some(Source::LastAssistant))
        }
        Pane::File => Some(Source::File),
        Pane::Knowledge => Some(Source::KnowledgeBody),
        Pane::Task => {
            if let Some(sel) = ask.task_selection.filter(|s| !s.is_empty()) {
                return Some(Source::TaskHeader(sel));
            }
            Some(Source::TaskDiff)
        }
    }
}

/// ⌘A over the chat selects the whole conversation. Elsewhere the shortcut is not ours
/// (a file tab has no selection).
pub fn cmd_a(ask: &Ask) -> Option<SelectAll> {
    match ask.pane {
        Pane::Chat => Some(SelectAll::Conversation),
        _ => None,
    }
}

/// The last assistant message's index, if the list has one.
pub fn last_assistant(items: &[ChatItem]) -> Option<usize> {
    items.iter().rposition(|i| matches!(i, ChatItem::Assistant { .. }))
}

/// Whether a block still exists in the list.
pub fn block_exists(items: &[ChatItem], block: Block) -> bool {
    match block {
        Block::User(i) => matches!(items.get(i), Some(ChatItem::User { .. })),
        Block::Assistant(i) => matches!(items.get(i), Some(ChatItem::Assistant { .. })),
        Block::Tool { msg, tool, .. } => matches!(items.get(msg), Some(ChatItem::Assistant { parts, .. }) if assistant_tool(parts, tool).is_some()),
    }
}

/// The text a source contributes, exactly as shown (never the truncated headline).
pub fn source_text(items: &[ChatItem], source: Source, file: Option<&str>, diff: Option<&str>, header: Option<&Doc>) -> Option<String> {
    match source {
        Source::Block(b) => block_text(items, b),
        Source::Selection(sel) => selection::document(items).selection_text(sel),
        Source::LastAssistant => block_text(items, Block::Assistant(last_assistant(items)?)),
        Source::File | Source::KnowledgeBody => file.map(str::to_owned),
        Source::TaskDiff => diff.map(str::to_owned),
        Source::TaskHeader(sel) => header.and_then(|doc| doc.selection_text(sel)),
    }
}

/// A block's whole text. A reply that has not started (no text and still live) and a result
/// that has not arrived contribute nothing, so the clipboard keeps its old content.
pub fn block_text(items: &[ChatItem], block: Block) -> Option<String> {
    match block {
        Block::User(i) => match items.get(i) {
            Some(ChatItem::User { text, .. }) => Some(text.clone()),
            _ => None,
        },
        Block::Assistant(i) => match items.get(i) {
            Some(ChatItem::Assistant { parts, .. }) => {
                let text = assistant_text(parts);
                (!text.is_empty()).then_some(text)
            }
            _ => None,
        },
        Block::Tool { msg, tool, part } => match items.get(msg) {
            Some(ChatItem::Assistant { parts, .. }) => assistant_tool(parts, tool).and_then(|t| tool_text(t, part)),
            _ => None,
        },
    }
}

fn tool_text(tool: &ToolRow, part: ToolPart) -> Option<String> {
    match part {
        ToolPart::Argument => (!tool.arg.is_empty()).then(|| tool.arg.clone()),
        ToolPart::Result => tool.result.clone(),
        ToolPart::Head => match (&tool.result, tool.ended()) {
            (Some(r), true) if !r.is_empty() => Some(r.clone()),
            _ => (!tool.arg.is_empty()).then(|| tool.arg.clone()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AssistantPart, ChatItem, ToolRow};

    fn items() -> Vec<ChatItem> {
        let mut t: ToolRow = ToolRow::start("bash", "sleep 1", 0);
        t.finish("ok".into(), 5);
        vec![
            ChatItem::User { id: None, at: "t".into(), text: "please run it".into(), attachments: vec![], steered: false, delivery: None, sent_after: 0 },
            ChatItem::Assistant { id: None, at: "t".into(), parts: vec![AssistantPart::Text("Running.".into()), AssistantPart::Tool(t), AssistantPart::Text("Done.".into())], status: Some("done".into()), usage: None, turns: None, live: false, meter: None },
            ChatItem::User { id: None, at: "t".into(), text: "thanks".into(), attachments: vec![], steered: false, delivery: None, sent_after: 0 },
            ChatItem::Assistant { id: None, at: "t".into(), parts: vec![], status: None, usage: None, turns: None, live: true, meter: None },
        ]
    }

    fn ask(pane: Pane, hovered: Option<Block>, selected: Option<Block>, selection: Option<TextSelection>) -> Ask {
        Ask { pane, hovered, selected, selection, task_selection: None }
    }

    #[test]
    fn cmd_c_takes_the_selection_then_the_chosen_block_then_the_hovered_one_then_the_last_reply() {
        let tool = Block::Tool { msg: 1, tool: 0, part: ToolPart::Result };
        let sel = TextSelection::new(crate::selection::DocPoint { block: 0, offset: 0 }, crate::selection::DocPoint { block: 0, offset: 3 });
        assert_eq!(cmd_c(&ask(Pane::Chat, Some(Block::User(2)), Some(tool), Some(sel))), Some(Source::Selection(sel)), "a drag wins over the old block choices");
        assert_eq!(cmd_c(&ask(Pane::Chat, Some(Block::User(2)), Some(tool), None)), Some(Source::Block(tool)));
        assert_eq!(cmd_c(&ask(Pane::Chat, Some(Block::User(2)), None, None)), Some(Source::Block(Block::User(2))));
        assert_eq!(cmd_c(&ask(Pane::Chat, None, None, None)), Some(Source::LastAssistant));
        assert_eq!(cmd_c(&ask(Pane::File, Some(Block::User(2)), None, Some(sel))), Some(Source::File));
        assert_eq!(cmd_c(&ask(Pane::Task, None, None, None)), Some(Source::TaskDiff));
        let header = TextSelection::new(crate::selection::DocPoint { block: 1, offset: 0 }, crate::selection::DocPoint { block: 1, offset: 11 });
        let mut asked = ask(Pane::Task, None, None, None);
        asked.task_selection = Some(header);
        assert_eq!(cmd_c(&asked), Some(Source::TaskHeader(header)), "a drag over the header wins over the diff");
        let empty = TextSelection::new(crate::selection::DocPoint { block: 1, offset: 3 }, crate::selection::DocPoint { block: 1, offset: 3 });
        asked.task_selection = Some(empty);
        assert_eq!(cmd_c(&asked), Some(Source::TaskDiff), "a press that dragged nothing leaves the diff alone");
    }

    #[test]
    fn a_task_header_source_copies_what_the_drag_over_the_header_covers() {
        let it = items();
        let doc = selection::task_header("Sort the rail", "261211-M1v7");
        let id = TextSelection::new(crate::selection::DocPoint { block: 1, offset: 0 }, crate::selection::DocPoint { block: 1, offset: 11 });
        assert_eq!(source_text(&it, Source::TaskHeader(id), None, None, Some(&doc)).as_deref(), Some("261211-M1v7"));
        let both = doc.all().expect("a header always has its two blocks");
        assert_eq!(source_text(&it, Source::TaskHeader(both), None, None, Some(&doc)).as_deref(), Some("Sort the rail\n261211-M1v7"));
        assert_eq!(source_text(&it, Source::TaskHeader(id), None, None, None), None, "without the header's document nothing is copied");
    }

    #[test]
    fn cmd_a_selects_the_whole_conversation_only_in_the_chat() {
        assert_eq!(cmd_a(&ask(Pane::Chat, Some(Block::User(0)), None, None)), Some(SelectAll::Conversation));
        assert_eq!(cmd_a(&ask(Pane::Chat, None, None, Some(TextSelection::new(crate::selection::DocPoint { block: 0, offset: 0 }, crate::selection::DocPoint { block: 1, offset: 2 })))), Some(SelectAll::Conversation));
        assert_eq!(cmd_a(&ask(Pane::File, None, None, None)), None);
    }

    #[test]
    fn each_block_gives_its_whole_text_and_missing_pieces_give_nothing() {
        let it = items();
        assert_eq!(block_text(&it, Block::User(0)).as_deref(), Some("please run it"));
        assert_eq!(block_text(&it, Block::Assistant(1)).as_deref(), Some("Running.\n\nDone."), "text parts join; the tool is left out");
        assert_eq!(block_text(&it, Block::Tool { msg: 1, tool: 0, part: ToolPart::Argument }).as_deref(), Some("sleep 1"));
        assert_eq!(block_text(&it, Block::Tool { msg: 1, tool: 0, part: ToolPart::Result }).as_deref(), Some("ok"));
        assert_eq!(block_text(&it, Block::Tool { msg: 1, tool: 0, part: ToolPart::Head }).as_deref(), Some("ok"), "an ended row shows its result");
        assert_eq!(block_text(&it, Block::Assistant(3)), None, "a reply that has not started has no text");
        assert_eq!(block_text(&it, Block::Assistant(9)), None);
        assert_eq!(block_text(&it, Block::Tool { msg: 1, tool: 3, part: ToolPart::Result }), None);
        let mut running: ToolRow = ToolRow::start("read", "a.rs", 0);
        assert_eq!(tool_text(&running, ToolPart::Head).as_deref(), Some("a.rs"), "a running row shows its argument");
        running.finish("", 1);
        assert_eq!(tool_text(&running, ToolPart::Result), None, "no result announced");
        assert_eq!(tool_text(&running, ToolPart::Head).as_deref(), Some("a.rs"));
    }

    #[test]
    fn a_selection_source_copies_the_rendered_range_across_blocks() {
        let it = items();
        let doc = selection::document(&it);
        let sel = TextSelection::new(crate::selection::DocPoint { block: 0, offset: 7 }, crate::selection::DocPoint { block: 1, offset: 8 });
        assert_eq!(source_text(&it, Source::Selection(sel), None, None, None).as_deref(), Some("run it\n\nRunning."));
        let _ = doc;
    }

    #[test]
    fn a_turn_s_meter_line_is_folded_detail_never_copied_or_selected_text() {
        let line = "turn 1 · this turn 100 in (40 cached) · 11 out · context 5 of a 150k window · session 100 in (40 cached) · 11 out · 0 s";
        let mut it = items();
        let Some(ChatItem::Assistant { meter, .. }) = it.get_mut(1) else { panic!("the assistant row") };
        *meter = Some(line.to_owned());
        assert_eq!(block_text(&it, Block::Assistant(1)).as_deref(), Some("Running.\n\nDone."), "a copy takes the reply's words, not its meter");
        assert_eq!(source_text(&it, Source::LastAssistant, None, None, None).as_deref(), None, "the last reply is the empty live one, meter or not");
        let doc = selection::document(&it);
        assert!(!doc.text().contains("turn 1"), "the conversation as selectable text has no meter line: {}", doc.text());
        let whole = doc.all().expect("the conversation has blocks");
        let copied = source_text(&it, Source::Selection(whole), None, None, None).unwrap();
        assert!(copied.contains("please run it") && copied.contains("Done.") && !copied.contains("turn 1"), "Select All then Copy takes the conversation and no meter line: {copied}");
    }

    #[test]
    fn sources_resolve_through_the_list_and_the_open_tabs() {
        let it = items();
        assert_eq!(last_assistant(&it), Some(3));
        assert_eq!(source_text(&it, Source::LastAssistant, None, None, None), None, "the last reply is still empty: nothing is copied");
        assert_eq!(source_text(&it[..3], Source::LastAssistant, None, None, None).as_deref(), Some("Running.\n\nDone."));
        assert_eq!(source_text(&it, Source::File, Some("fn main(){}"), None, None).as_deref(), Some("fn main(){}"));
        assert_eq!(source_text(&it, Source::File, None, None, None), None, "a file that did not load copies nothing");
        assert_eq!(source_text(&it, Source::TaskDiff, None, Some("+ a\n- b\n"), None).as_deref(), Some("+ a\n- b\n"));
        assert!(block_exists(&it, Block::Tool { msg: 1, tool: 0, part: ToolPart::Head }));
        assert!(!block_exists(&it, Block::Tool { msg: 1, tool: 1, part: ToolPart::Head }));
        assert!(!block_exists(&it, Block::User(1)));
    }
}
