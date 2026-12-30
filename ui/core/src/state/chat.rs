use super::*;

#[derive(Debug, Clone, PartialEq)]
pub struct ToolRow {
    pub name: String,
    pub headline: Option<String>,
    pub arg: String,
    pub result: Option<String>,
    pub failed: bool,
    pub started_ms: i64,
    pub ended_ms: Option<i64>,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AssistantPart {
    Text(String),
    Thinking(String),
    Tool(ToolRow),
    Files(Vec<crate::sent::SentFile>),
}

pub fn files_push(parts: &mut Vec<AssistantPart>, file: crate::sent::SentFile) {
    match parts.last_mut() {
        Some(AssistantPart::Files(files)) => files.push(file),
        _ => parts.push(AssistantPart::Files(vec![file])),
    }
}

pub fn assistant_files(parts: &[AssistantPart]) -> impl Iterator<Item = &crate::sent::SentFile> {
    parts.iter().filter_map(|p| match p { AssistantPart::Files(files) => Some(files.iter()), _ => None }).flatten()
}

pub fn is_picture_path(path: &str) -> bool {
    let ext = path.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp")
}

pub fn is_markdown_path(path: &str) -> bool {
    let ext = path.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "md" | "markdown")
}

#[derive(Debug, Clone, PartialEq)]
pub enum Delivery {
    Sending,
    NotSent(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChatItem {
    User { id: Option<i64>, at: String, text: String, attachments: Vec<String>, steered: bool, delivery: Option<Delivery>, sent_after: i64 },
    Reminder { id: Option<i64>, at: String, text: String, source: crate::model::WakeSource },
    Assistant { id: Option<i64>, at: String, parts: Vec<AssistantPart>, status: Option<String>, usage: Option<Value>, turns: Option<i64>, live: bool, meter: Option<String> },
    Gap { missing: usize, before: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Hole {
    pub at: usize,
    pub missing: usize,
}

pub fn reminder_subject(source: &crate::model::WakeSource) -> String {
    let count = if source.coalesced > 1 { format!(" · {} fires", source.coalesced) } else { String::new() };
    if source.subscription.trim().is_empty() {
        return format!("{} · {}{count}", source.kind, source.condition);
    }
    format!("{} subscription {} · {}{count}", source.kind, source.subscription, source.condition)
}

pub fn round_wake(items: &[ChatItem]) -> Option<crate::model::WakeSource> {
    let mut opener: Option<&crate::model::WakeSource> = None;
    for item in items {
        match item {
            ChatItem::User { steered: false, .. } => opener = None,
            ChatItem::User { steered: true, .. } => {}
            ChatItem::Reminder { source, .. } => opener = source.is_wake().then_some(source),
            ChatItem::Assistant { .. } | ChatItem::Gap { .. } => {}
        }
    }
    opener.cloned()
}

pub fn meter_line(meter: Option<&Value>) -> Option<String> {
    meter.and_then(|m| m.get("line")).and_then(Value::as_str).filter(|line| !line.trim().is_empty()).map(str::to_owned)
}

pub fn meter_turn(line: &str) -> Option<usize> {
    line.strip_prefix("turn ")?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

pub fn details_present(usage: Option<&Value>, status: Option<&str>, meter: Option<&str>) -> bool {
    usage.is_some() || status.is_some() || meter.is_some()
}

pub fn details_summary(usage: Option<&Value>, status: Option<&str>, calls: usize, turn: usize) -> String {
    let mut parts = Vec::new();
    if let Some(tokens) = usage.and_then(crate::strings::tokens) {
        parts.push(tokens);
    } else if let Some(status) = status.filter(|s| *s != "done") {
        parts.push(status.to_owned());
    }
    parts.push(crate::strings::count("chat.tool_count", calls as u64, "tool", "tools"));
    parts.push(crate::strings::tf("chat.details_turn", &[("n", &turn.to_string())]));
    parts.join(" · ")
}

pub fn details_row(usage: Option<&Value>, status: Option<&str>, meter: Option<&str>, calls: usize, turn: usize, live: bool) -> Option<String> {
    if !live && !details_present(usage, status, meter) {
        return None;
    }
    Some(details_summary(usage, status, calls, turn))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outbox {
    pub text: String,
    pub attachments: Vec<String>,
}

pub fn person_message(sent_after: i64, text: String, attachments: Vec<String>, steered: bool, delivery: Option<Delivery>) -> ChatItem {
    ChatItem::User { id: None, at: chrono::Local::now().to_rfc3339(), text, attachments, steered, delivery, sent_after }
}

fn sending_at(items: &[ChatItem]) -> Option<usize> {
    items.iter().enumerate().rev().take_while(|(_, item)| is_live(item)).find_map(|(i, item)| matches!(item, ChatItem::User { id: None, delivery: Some(Delivery::Sending), .. }).then_some(i))
}

pub fn sending_text(items: &[ChatItem]) -> Option<String> {
    match items.get(sending_at(items)?) {
        Some(ChatItem::User { text, .. }) => Some(text.clone()),
        _ => None,
    }
}

pub fn person_taken(items: &mut [ChatItem]) -> bool {
    let Some(i) = sending_at(items) else { return false };
    if let Some(ChatItem::User { delivery, .. }) = items.get_mut(i) {
        *delivery = None;
    }
    true
}

pub fn person_not_sent(items: &mut [ChatItem], reason: String) -> bool {
    let Some(i) = sending_at(items) else { return false };
    if let Some(ChatItem::User { delivery, .. }) = items.get_mut(i) {
        *delivery = Some(Delivery::NotSent(reason));
    }
    true
}

pub fn person_withdrawn(items: &mut Vec<ChatItem>) -> bool {
    let Some(i) = sending_at(items) else { return false };
    items.remove(i);
    true
}

pub fn person_stands(items: &mut Vec<ChatItem>, item: ChatItem) {
    let blank = if let Some(ChatItem::Assistant { parts, live, .. }) = items.last_mut() {
        *live = false;
        parts.is_empty()
    } else {
        false
    };
    if blank {
        items.pop();
    }
    items.push(item);
}

fn unsent_saying(item: &ChatItem, text: &str) -> bool {
    matches!(item, ChatItem::User { id: None, text: t, delivery: Some(Delivery::NotSent(_)), .. } if t == text)
}

pub fn unsent_at(items: &[ChatItem], shown: usize, text: &str) -> Option<usize> {
    if items.get(shown).is_some_and(|item| unsent_saying(item, text)) {
        return Some(shown);
    }
    items.iter().rposition(|item| unsent_saying(item, text))
}

pub fn assistant_text(parts: &[AssistantPart]) -> String {
    parts.iter().filter_map(|p| match p { AssistantPart::Text(t) => Some(t.as_str()), _ => None }).collect::<Vec<_>>().join("\n\n")
}

pub fn assistant_thinking(parts: &[AssistantPart]) -> String {
    parts.iter().filter_map(|p| match p { AssistantPart::Thinking(t) => Some(t.as_str()), _ => None }).collect::<Vec<_>>().join("\n\n")
}

pub fn assistant_tools(parts: &[AssistantPart]) -> impl Iterator<Item = &ToolRow> {
    parts.iter().filter_map(|p| match p { AssistantPart::Tool(t) => Some(t), _ => None })
}

pub fn assistant_tool_count(parts: &[AssistantPart]) -> usize {
    parts.iter().filter(|p| matches!(p, AssistantPart::Tool(_))).count()
}

pub fn assistant_tool(parts: &[AssistantPart], n: usize) -> Option<&ToolRow> {
    assistant_tools(parts).nth(n)
}

pub fn assistant_tool_mut(parts: &mut [AssistantPart], n: usize) -> Option<&mut ToolRow> {
    parts.iter_mut().filter_map(|p| match p { AssistantPart::Tool(t) => Some(t), _ => None }).nth(n)
}

pub fn assistant_is_blank(parts: &[AssistantPart]) -> bool {
    parts.iter().all(|p| match p {
        AssistantPart::Text(t) => t.is_empty(),
        AssistantPart::Thinking(t) => t.is_empty(),
        AssistantPart::Tool(_) | AssistantPart::Files(_) => false,
    })
}

pub fn message_parts(m: &Message) -> Vec<AssistantPart> {
    let mut parts = Vec::new();
    if let Some(thinking) = m.thinking.as_deref().filter(|t| !t.trim().is_empty()) {
        parts.push(AssistantPart::Thinking(thinking.to_owned()));
    }
    if let Some(calls) = m.tool_calls.as_ref().and_then(Value::as_array) {
        parts.extend(calls.iter().filter_map(ToolRow::from_transcript).map(AssistantPart::Tool));
    }
    if !m.text.is_empty() {
        parts.push(AssistantPart::Text(m.text.clone()));
    }
    parts
}

pub fn message_parts_with(m: &Message, sent: &BTreeMap<String, crate::sent::SentFile>) -> Vec<AssistantPart> {
    let mut parts = message_parts(m);
    if m.role == "assistant" {
        let files: Vec<crate::sent::SentFile> = m.attachments.iter().flatten().filter_map(|id| sent.get(id).cloned()).collect();
        if !files.is_empty() {
            parts.push(AssistantPart::Files(files));
        }
    }
    parts
}

pub fn message_shown(m: &Message) -> bool {
    m.role != "assistant" || m.status.as_deref() != Some("done") || !assistant_is_blank(&message_parts(m))
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reader {
    pub top: f32,
    pub following: bool,
    pub unseen: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatState {
    pub project: String,
    pub session_id: Option<String>,
    pub loaded: bool,
    pub reader: Option<Reader>,
    pub ended: bool,
    pub draft: String,
    pub items: Vec<ChatItem>,
    pub history: std::rc::Rc<Vec<crate::model::Message>>,
    pub older_count: usize,
    pub older_loading: bool,
    pub holes: Vec<Hole>,
    pub hole_loading: BTreeSet<i64>,
    pub trimmed: usize,
    pub streaming: bool,
    pub hint: Option<String>,
    pub turn_error: Option<String>,
    pub stream_opened: bool,
    pub stream_dropped: bool,
    pub turn_full: bool,
    pub turn_started_ms: Option<i64>,
    pub expanded_tools: BTreeSet<(usize, usize)>,
    pub expanded_tool_groups: BTreeSet<(usize, usize)>,
    pub collapsed_tool_groups: BTreeSet<(usize, usize)>,
    pub expanded_earlier_steps: BTreeSet<usize>,
    pub expanded_details: BTreeSet<usize>,
    pub strip_folded: bool,
    pub selected_block: Option<crate::copy::Block>,
    pub turn: Turn,
    pub queue: Vec<Queued>,
    pub queue_revision: u64,
    pub queue_outbox: Vec<Outbox>,
    pub queue_waiting: Vec<QueueChange>,
    pub queue_busy: bool,
    pub queue_resync: bool,
    pub queue_in_flight: Option<u64>,
    pub queue_edit: Option<u64>,
    pub queue_selected: Option<u64>,
    pub queue_refused: bool,
    pub queue_prompt: bool,
    pub queue_owed: Vec<String>,
    pub tasks_created: Option<Vec<String>>,
    pub bot_name: Option<String>,
    pub bot_goal: Option<String>,
    pub subscriptions: Option<Vec<crate::bot::Subscription>>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub permission: Option<String>,
    pub models_available: Vec<ModelChoice>,
    pub editing: Option<(String, String)>,
    pub rename_error: Option<(String, String)>,
    pub rename_prev: Option<(String, String)>,
    pub attachments: crate::attach::Attachments,
    pub sent: BTreeMap<String, crate::sent::SentFile>,
    pub model_changing: bool,
    pub notices: Vec<(String, String)>,
    pub context: Option<crate::context::Context>,
    pub markdown: std::rc::Rc<std::cell::RefCell<crate::markdown::Cache>>,
    pub live_watermark: i64,
    pub turn_start_watermark: i64,
    pub tail_refresh_left: u8,
    pub tail_refresh_pending: bool,
}

impl ChatState {
    pub fn newest_held(&self) -> i64 {
        self.history.iter().map(|m| m.id).max().unwrap_or(0)
    }

    pub fn settled_watermark(&self) -> i64 {
        self.history.iter().take_while(|m| !(m.role == "assistant" && m.status.as_deref() == Some("streaming"))).map(|m| m.id).max().unwrap_or(0)
    }

    pub fn turn_error_line(&self) -> Option<String> {
        self.turn_error.as_deref().map(|e| e.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_owned())
    }

    pub fn older_line(&self) -> Option<String> {
        if self.older_count == 0 {
            return None;
        }
        if self.older_loading {
            return Some(crate::strings::t("chat.older_loading").to_owned());
        }
        Some(crate::strings::tf("chat.older", &[("n", &self.older_count.to_string())]))
    }

    pub fn trim_line(&self) -> Option<String> {
        (self.trimmed > 0).then(|| crate::strings::tf("chat.trimmed", &[("n", &self.trimmed.to_string())]))
    }

    pub fn gap_line(&self, before: i64, missing: usize) -> String {
        if self.hole_loading.contains(&before) {
            return crate::strings::t("chat.gap_loading").to_owned();
        }
        crate::strings::tf("chat.gap", &[("n", &missing.to_string())])
    }

    pub fn forget_parses(&mut self) {
        self.markdown.borrow_mut().clear();
    }
}

fn chat_item(m: &crate::model::Message, sent: &BTreeMap<String, crate::sent::SentFile>) -> ChatItem {
    let id = Some(m.id);
    match m.role.as_str() {
        "user" => match m.source.as_ref().filter(|source| source.is_wake()) {
            Some(source) => ChatItem::Reminder { id, at: m.at.clone(), text: m.text.clone(), source: source.clone() },
            None => ChatItem::User { id, at: m.at.clone(), text: m.text.clone(), attachments: m.attachments.clone().unwrap_or_default(), steered: m.status.as_deref() == Some("steered"), delivery: None, sent_after: 0 },
        },
        _ => {
            let meter = meter_line(m.meter.as_ref());
            ChatItem::Assistant { id, at: m.at.clone(), parts: message_parts_with(m, sent), status: m.status.clone(), usage: m.usage.clone(), turns: m.turns, live: false, meter }
        }
    }
}

fn held_items(history: &[crate::model::Message], holes: &[Hole], sent: &BTreeMap<String, crate::sent::SentFile>) -> Vec<ChatItem> {
    let mut out = Vec::with_capacity(history.len() + holes.len());
    for (i, m) in history.iter().enumerate() {
        for hole in holes.iter().filter(|hole| hole.at == i && i > 0) {
            out.push(ChatItem::Gap { missing: hole.missing, before: m.id });
        }
        if m.role != "system" && message_shown(m) {
            out.push(chat_item(m, sent));
        }
    }
    out
}

pub fn item_keys(items: &[ChatItem]) -> Vec<ItemKey> {
    let mut live = 0usize;
    items.iter().map(|item| match item {
        ChatItem::User { id, .. } | ChatItem::Reminder { id, .. } | ChatItem::Assistant { id, .. } => match id {
            Some(id) => ItemKey::Row(*id),
            None => {
                live += 1;
                ItemKey::Live(live - 1)
            }
        },
        ChatItem::Gap { before, .. } => ItemKey::Gap(*before),
    }).collect()
}

fn chat_notices(messages: &[crate::model::Message]) -> Vec<(String, String)> {
    messages.iter().filter(|m| m.role == "system").map(|m| (m.at.clone(), m.text.clone())).collect()
}

fn remap_sets(chat: &mut ChatState, edits: &[crate::viewport::RowEdit]) {
    if edits.is_empty() {
        return;
    }
    chat.expanded_tools = chat.expanded_tools.iter().filter_map(|(i, t)| remap_row(*i, edits).map(|n| (n, *t))).collect();
    chat.expanded_tool_groups = chat.expanded_tool_groups.iter().filter_map(|(i, g)| remap_row(*i, edits).map(|n| (n, *g))).collect();
    chat.collapsed_tool_groups = chat.collapsed_tool_groups.iter().filter_map(|(i, g)| remap_row(*i, edits).map(|n| (n, *g))).collect();
    chat.expanded_earlier_steps = chat.expanded_earlier_steps.iter().filter_map(|i| remap_row(*i, edits)).collect();
    chat.expanded_details = chat.expanded_details.iter().filter_map(|i| remap_row(*i, edits)).collect();
}

pub fn is_live(item: &ChatItem) -> bool {
    matches!(item, ChatItem::User { id: None, .. } | ChatItem::Reminder { id: None, .. } | ChatItem::Assistant { id: None, .. })
}

fn is_person(m: &crate::model::Message) -> bool {
    m.role == "user" && !m.source.as_ref().is_some_and(|source| source.is_wake())
}

pub fn same_images(m: &crate::model::Message, attachments: &[String]) -> bool {
    !attachments.is_empty() && m.attachments.as_deref() == Some(attachments)
}

pub(super) enum Kept {
    None,
    All,
    Arrived(Vec<crate::model::Message>),
    Unrecorded(usize),
}

fn recorded(item: &ChatItem, rows: &mut Vec<&crate::model::Message>) -> bool {
    match item {
        ChatItem::User { id: None, text, attachments, sent_after, .. } => match rows.iter().position(|m| m.id > *sent_after && (m.text == *text || same_images(m, attachments))) {
            Some(at) => {
                rows.remove(at);
                true
            }
            None => false,
        },
        _ => false,
    }
}

pub(super) const TAIL_REFRESH_LIMIT: u8 = 5;

fn replaced(item: &ChatItem, rows: &mut Vec<&crate::model::Message>, page_start: usize) -> bool {
    match item {
        ChatItem::User { id: None, delivery, sent_after, .. } => recorded(item, rows) || (delivery.is_none() && (*sent_after as usize) < page_start),
        ChatItem::Assistant { id: None, .. } => false,
        _ => true,
    }
}

fn blank_live_assistant(item: &ChatItem) -> bool {
    match item {
        ChatItem::Assistant { id: None, parts, meter, status, .. } => {
            assistant_is_blank(parts) && meter.is_none() && status.as_deref() != Some("error")
        }
        _ => false,
    }
}

pub(super) fn live_assistant_unrecorded(chat: &ChatState) -> bool {
    chat.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, .. }) && !blank_live_assistant(item))
}

fn kept_live(chat: &ChatState, history: &[crate::model::Message], kept: &Kept) -> Vec<(ChatItem, Option<i64>)> {
    let mut rows: Vec<&crate::model::Message> = match kept {
        Kept::Arrived(rows) => rows.iter().filter(|m| is_person(m)).collect(),
        _ => history.iter().filter(|m| is_person(m)).collect(),
    };
    let keep: Vec<bool> = match kept {
        Kept::None => return Vec::new(),
        Kept::All => chat.items.iter().map(|item| is_live(item)).collect(),
        Kept::Arrived(_) => chat.items.iter().map(|item| is_live(item) && !recorded(item, &mut rows)).collect(),
        Kept::Unrecorded(page_start) => chat.items.iter().map(|item| is_live(item) && !replaced(item, &mut rows, *page_start)).collect(),
    };
    let mut out = Vec::new();
    let mut preceding_assistant: Option<i64> = None;
    for (item, keep) in chat.items.iter().zip(keep) {
        if let ChatItem::Assistant { id: Some(id), .. } = item {
            preceding_assistant = Some(*id);
        }
        if keep {
            out.push((item.clone(), preceding_assistant));
        }
    }
    out
}

fn pair_live_assistant(live: &[(ChatItem, Option<i64>)], covered: &mut BTreeSet<i64>, replaced_live: &mut BTreeSet<usize>, li: usize, m: &crate::model::Message) {
    let parts = match &live[li].0 {
        ChatItem::Assistant { parts, .. } => parts,
        _ => return,
    };
    if assistant_is_blank(parts) {
        replaced_live.insert(li);
        return;
    }
    let live_text = assistant_text(parts);
    let live_steps = parts.iter().any(|p| match p {
        AssistantPart::Thinking(t) => !t.is_empty(),
        AssistantPart::Tool(_) | AssistantPart::Files(_) => true,
        AssistantPart::Text(_) => false,
    });
    if m.status.as_deref() != Some("done") && (live_steps || m.text.chars().count() < live_text.chars().count()) {
        covered.insert(m.id);
    } else {
        replaced_live.insert(li);
    }
}

fn reconcile_live_assistants(chat: &ChatState, history: &[crate::model::Message], live: &[(ChatItem, Option<i64>)]) -> (BTreeSet<i64>, Vec<usize>) {
    let candidates: Vec<&crate::model::Message> = history
        .iter()
        .filter(|m| m.role == "assistant" && m.id > chat.live_watermark && message_shown(m))
        .collect();
    let positions: Vec<usize> = live
        .iter()
        .enumerate()
        .filter_map(|(i, (item, _))| matches!(item, ChatItem::Assistant { .. }).then_some(i))
        .collect();
    let mut covered = BTreeSet::new();
    let mut replaced_live = BTreeSet::new();
    for (k, &li) in positions.iter().enumerate() {
        if let Some(m) = candidates.get(k) {
            pair_live_assistant(live, &mut covered, &mut replaced_live, li, m);
        }
    }
    for &li in positions.iter().skip(candidates.len()) {
        if blank_live_assistant(&live[li].0) {
            replaced_live.insert(li);
            continue;
        }
        let Some(preceding) = live[li].1 else { continue };
        let ChatItem::Assistant { parts, .. } = &live[li].0 else { continue };
        let live_text = assistant_text(parts);
        if live_text.is_empty() {
            continue;
        }
        if history.iter().any(|m| {
            m.id == preceding && m.id > chat.turn_start_watermark && m.role == "assistant" && m.status.as_deref() == Some("done") && message_shown(m) && !candidates.contains(&m)
                && m.text.ends_with(&live_text)
                && parts.iter().all(|p| match p {
                    AssistantPart::Text(_) => true,
                    AssistantPart::Thinking(t) => t.is_empty() || m.thinking.as_deref().is_some_and(|mt| mt.contains(t.as_str())),
                    AssistantPart::Tool(t) => m.tool_calls.as_ref().and_then(Value::as_array).is_some_and(|calls| calls.iter().any(|c| c.get("name").and_then(Value::as_str) == Some(t.name.as_str()))),
                    AssistantPart::Files(_) => m.attachments.as_ref().is_some_and(|a| !a.is_empty()),
                })
        }) {
            replaced_live.insert(li);
        }
    }
    (covered, replaced_live.into_iter().collect())
}

pub(super) fn apply_held(chat: &mut ChatState, history: Vec<crate::model::Message>, holes: Vec<Hole>, older: usize, kept: Kept) {
    let old_keys = item_keys(&chat.items);
    let mut live = kept_live(chat, &history, &kept);
    let (covered, removed) = reconcile_live_assistants(chat, &history, &mut live);
    for li in removed.into_iter().rev() {
        live.remove(li);
    }
    let mut items: Vec<ChatItem> = held_items(&history, &holes, &chat.sent)
        .into_iter()
        .filter(|item| !matches!(item, ChatItem::Assistant { id: Some(id), .. } if covered.contains(id)))
        .collect();
    items.extend(live.into_iter().map(|(item, _)| item));
    let edits = item_edits(&old_keys, &item_keys(&items));
    chat.items = items;
    chat.notices = chat_notices(&history);
    chat.history = std::rc::Rc::new(history);
    chat.holes = holes;
    chat.older_count = older;
    remap_sets(chat, &edits);
}

pub const HELD_MESSAGES: usize = 2000;
pub const HELD_CHARS: usize = 400_000;

pub(super) fn message_chars(m: &crate::model::Message) -> usize {
    let calls = m.tool_calls.as_ref().map(|calls| calls.to_string().chars().count()).unwrap_or(0);
    m.text.chars().count() + calls
}

fn row_positions(older: usize, rows: usize, holes: &[Hole]) -> Vec<usize> {
    let mut out = Vec::with_capacity(rows);
    let mut at = older;
    let mut next = 0usize;
    for i in 0..rows {
        while next < holes.len() && holes[next].at <= i {
            at += holes[next].missing;
            next += 1;
        }
        out.push(at);
        at += 1;
    }
    out
}

fn row_behind(row: &crate::model::Message, old: &crate::model::Message) -> bool {
    if row.status.as_deref() != Some("streaming") {
        return false;
    }
    old.status.as_deref() == Some("done") || (row.text.chars().count() < old.text.chars().count()) || (row.text.is_empty() && !old.text.is_empty())
}

pub(super) fn held_with(chat: &ChatState, incoming: Vec<crate::model::Message>, page_older: usize) -> (Vec<crate::model::Message>, Vec<Hole>, usize) {
    if chat.history.is_empty() {
        return (incoming, Vec::new(), page_older);
    }
    if incoming.is_empty() {
        return (chat.history.as_ref().clone(), chat.holes.clone(), chat.older_count);
    }
    let incoming: Vec<crate::model::Message> = incoming
        .into_iter()
        .map(|m| match chat.history.iter().find(|old| old.id == m.id) {
            Some(old) if row_behind(&m, old) => old.clone(),
            _ => m,
        })
        .collect();
    let positions = row_positions(chat.older_count, chat.history.len(), &chat.holes);
    let incoming_ids: BTreeSet<i64> = incoming.iter().map(|m| m.id).collect();
    let mut by_position: BTreeMap<usize, crate::model::Message> = BTreeMap::new();
    for (m, at) in chat.history.iter().zip(positions) {
        if !incoming_ids.contains(&m.id) {
            by_position.insert(at, m.clone());
        }
    }
    for (k, m) in incoming.into_iter().enumerate() {
        by_position.insert(page_older + k, m);
    }
    let mut history = Vec::with_capacity(by_position.len());
    let mut holes = Vec::new();
    let mut older = 0usize;
    let mut previous: Option<usize> = None;
    for (at, m) in by_position {
        match previous {
            Some(before) => {
                if at > before + 1 {
                    holes.push(Hole { at: history.len(), missing: at - before - 1 });
                }
            }
            None => older = at,
        }
        history.push(m);
        previous = Some(at);
    }
    (history, holes, older)
}

pub(super) fn trim_held(chat: &mut ChatState) {
    if chat.older_loading || !chat.hole_loading.is_empty() || !chat.reader.is_none_or(|r| r.following) {
        return;
    }
    let mut carried: usize = chat.history.iter().map(message_chars).sum();
    let mut dropped = 0usize;
    while chat.history.len() - dropped > 1 && (chat.history.len() - dropped > HELD_MESSAGES || carried > HELD_CHARS) {
        carried = carried.saturating_sub(message_chars(&chat.history[dropped]));
        dropped += 1;
    }
    if dropped == 0 {
        return;
    }
    let positions = row_positions(chat.older_count, chat.history.len(), &chat.holes);
    let older = positions[dropped];
    let rest: Vec<crate::model::Message> = chat.history[dropped..].to_vec();
    let holes: Vec<Hole> = chat.holes.iter().filter(|hole| hole.at > dropped).map(|hole| Hole { at: hole.at - dropped, missing: hole.missing }).collect();
    apply_held(chat, rest, holes, older, Kept::All);
    chat.trimmed += dropped;
}
