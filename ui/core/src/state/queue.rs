use super::*;
use crate::api::QueueView;

pub(super) fn waiting(c: &ChatState) -> bool {
    !c.queue.is_empty() || !c.queue_outbox.is_empty()
}

pub(super) fn held_ids(c: &ChatState) -> Vec<u64> {
    c.queue.iter().filter(|q| Some(q.id) != c.queue_in_flight).map(|q| q.id).collect()
}

pub(super) fn queue_floor(c: &ChatState) -> usize {
    match c.queue_in_flight.and_then(|id| c.queue.iter().position(|q| q.id == id)) {
        Some(pos) => pos + 1,
        None => 0,
    }
}

fn queue_pump(c: &mut ChatState, sid: &str, project: &str) -> Vec<Effect> {
    if c.queue_in_flight.is_some() || c.queue_refused || !matches!(c.turn.phase, Phase::Streaming) {
        return Vec::new();
    }
    let Some(q) = c.queue.first() else { return Vec::new() };
    c.queue_in_flight = Some(q.id);
    vec![Effect::QueueSend(sid.to_owned(), project.to_owned(), q.id)]
}

pub(super) fn queue_maybe_pump(c: &mut ChatState, project: &str) -> Vec<Effect> {
    let Some(sid) = c.session_id.clone().filter(|s| !s.is_empty()) else { return Vec::new() };
    queue_pump(c, &sid, project)
}

pub(super) fn queue_flush(c: &mut ChatState, project: &str) -> Vec<Effect> {
    let Some(sid) = c.session_id.clone().filter(|s| !s.is_empty()) else { return Vec::new() };
    if c.queue_busy {
        return Vec::new();
    }
    let change = match (c.queue_outbox.first(), c.queue_waiting.first()) {
        (Some(row), _) => QueueChange::Hold { text: row.text.clone(), attachments: row.attachments.clone() },
        (None, Some(change)) => change.clone(),
        (None, None) => return Vec::new(),
    };
    c.queue_busy = true;
    vec![Effect::Queue(sid, project.to_owned(), change)]
}

pub(super) fn queue_resync(c: &mut ChatState, sid: &str) -> Vec<Effect> {
    if c.queue_resync {
        c.queue_resync = false;
        vec![Effect::QueueLoad(sid.to_owned())]
    } else {
        Vec::new()
    }
}

pub(super) fn queue_take_view(c: &mut ChatState, view: QueueView, whole: bool) {
    if view.revision < c.queue_revision {
        return;
    }
    c.queue_revision = view.revision;
    let posted = c.queue_in_flight;
    if whole {
        let mut rows: Vec<Queued> = c.queue.iter().filter(|q| Some(q.id) == posted).cloned().collect();
        rows.extend(view.queue.into_iter().filter(|q| Some(q.id) != posted));
        c.queue = rows;
    } else {
        for row in view.queue {
            if Some(row.id) != posted && !c.queue.iter().any(|q| q.id == row.id) {
                c.queue.push(row);
            }
        }
    }
}

pub fn reset_queue(c: &mut ChatState) {
    c.queue.clear();
    c.queue_revision = 0;
    c.queue_outbox.clear();
    c.queue_waiting.clear();
    c.queue_busy = false;
    c.queue_resync = false;
    c.queue_in_flight = None;
    c.queue_edit = None;
    c.queue_selected = None;
    c.queue_refused = false;
    c.queue_prompt = false;
    c.queue_owed.clear();
}

pub(super) fn queue_fix_choices(c: &mut ChatState) {
    if c.queue.is_empty() {
        c.queue_in_flight = None;
    }
    if !c.queue.iter().any(|q| Some(q.id) == c.queue_edit) {
        c.queue_edit = None;
    }
    if !c.queue.iter().any(|q| Some(q.id) == c.queue_selected) {
        c.queue_selected = if waiting(c) { c.queue.first().map(|q| q.id) } else { None };
    }
}

pub fn queue_after_change(c: &mut ChatState) {
    queue_fix_choices(c);
    c.queue_refused = false;
    queue_settle(c);
}

pub fn queue_settle(c: &mut ChatState) {
    c.queue_prompt = waiting(c) && !c.turn.is_running() && !c.streaming && !c.ended && !c.queue_refused;
}

pub(super) fn take_back(c: &mut ChatState, project: &str, id: u64, fx: &mut Vec<Effect>) {
    let posted = c.queue_in_flight == Some(id);
    c.queue.retain(|q| q.id != id);
    if posted {
        c.queue_in_flight = None;
    } else {
        c.queue_waiting.push(QueueChange::Delete(id));
    }
    if c.queue_edit == Some(id) {
        c.queue_edit = None;
    }
    queue_after_change(c);
    fx.extend(queue_flush(c, project));
    fx.extend(queue_maybe_pump(c, project));
}

pub(super) fn reorder(c: &mut ChatState, project: &str) -> Vec<Effect> {
    let ids = held_ids(c);
    c.queue_waiting.push(QueueChange::Order(ids));
    queue_flush(c, project)
}

pub(super) fn taken_by_the_answer(c: &mut ChatState, id: u64) -> bool {
    let row = c.queue.iter().find(|q| q.id == id).cloned();
    if row.is_none() && c.queue_in_flight != Some(id) {
        return false;
    }
    c.queue.retain(|q| q.id != id);
    if c.queue_in_flight == Some(id) {
        c.queue_in_flight = None;
    }
    if let Some(row) = row {
        c.queue_owed.push(row.text.clone());
        let sent_after = c.newest_held();
        person_stands(&mut c.items, person_message(sent_after, row.text, row.attachments, true, None));
    }
    true
}

pub fn reconcile_queue(c: &mut ChatState, messages: Option<&[crate::model::Message]>, before: i64, running: bool) {
    if !running {
        c.queue_owed.clear();
    }
    if let Some(id) = c.queue_in_flight {
        let posted = c.queue.iter().find(|q| q.id == id).cloned();
        let held = posted.as_ref().is_some_and(|row| {
            messages.is_some_and(|msgs| {
                let is_person = |m: &crate::model::Message| m.role == "user" && m.source.is_none();
                let is_row = |m: &crate::model::Message| m.text == row.text || same_images(m, &row.attachments);
                let people: Vec<&crate::model::Message> = msgs.iter().filter(|m| m.id > before && is_person(m)).collect();
                people.last().copied().is_some_and(is_row)
                    || people.iter().any(|m| is_row(m) && matches!(m.status.as_deref(), Some("steered" | "queued")))
            })
        });
        match posted {
            None => c.queue_in_flight = None,
            Some(row) if held => {
                c.queue_owed.push(row.text.clone());
                c.queue.retain(|q| q.id != id);
                c.queue_in_flight = None;
                queue_after_change(c);
            }
            Some(_) if running => return,
            Some(_) => c.queue_in_flight = None,
        }
    }
    queue_settle(c);
}
