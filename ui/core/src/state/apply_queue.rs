use super::*;
use crate::api::QueuedReply;

fn chat_showing(state: &AppState, sid: &str) -> Option<String> {
    let key = session_chat_key(state, sid);
    state.chat.get(&key).filter(|c| c.session_id.as_deref() == Some(sid)).map(|_| key)
}

fn give_back(c: &mut ChatState, text: String, attachments: Vec<String>, e: &ApiError) {
    if c.draft.is_empty() {
        c.draft = text;
    } else {
        c.draft = format!("{text}\n{}", c.draft);
    }
    for id in &attachments {
        c.attachments.restore(id);
    }
    if !c.attachments.refused_no_vision(e.code(), &e.message(), c.model.as_deref()) {
        c.hint = Some(e.message());
    }
}

fn unstart(c: &mut ChatState) {
    if matches!(c.items.last(), Some(ChatItem::Assistant { parts, live: true, .. }) if parts.is_empty()) {
        c.items.pop();
    }
    if matches!(c.items.last(), Some(ChatItem::User { id: None, steered: false, .. })) {
        c.items.pop();
    }
    let _ = c.turn.on(TurnEvent::StreamEnded);
    c.streaming = c.turn.is_running();
    c.turn_started_ms = None;
}

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::QueueChanged(sid, change, res) => {
            let Some(key) = chat_showing(state, &sid) else { return fx };
            let c = state.chat.get_mut(&key).expect("a chat that was just found");
            c.queue_busy = false;
            let project = c.project.clone();
            match (*change, res) {
                (QueueChange::Hold { text: _, attachments: _ }, Ok(view)) => {
                    if !c.queue_outbox.is_empty() {
                        c.queue_outbox.remove(0);
                    }
                    queue_take_view(c, view, c.queue_waiting.is_empty());
                    queue_fix_choices(c);
                    queue_settle(c);
                    fx.extend(queue_flush(c, &project));
                    fx.extend(queue_maybe_pump(c, &project));
                }
                (QueueChange::Hold { text, attachments }, Err(e)) => {
                    if !c.queue_outbox.is_empty() {
                        c.queue_outbox.remove(0);
                    }
                    give_back(c, text, attachments, &e);
                    queue_fix_choices(c);
                    queue_settle(c);
                    fx.extend(queue_flush(c, &project));
                }
                (_, Ok(view)) => {
                    if !c.queue_waiting.is_empty() {
                        c.queue_waiting.remove(0);
                    }
                    let last = c.queue_waiting.is_empty();
                    queue_take_view(c, view, last);
                    queue_fix_choices(c);
                    queue_settle(c);
                    fx.extend(queue_flush(c, &project));
                    if last {
                        fx.extend(queue_resync(c, &sid));
                    }
                    fx.extend(queue_maybe_pump(c, &project));
                }
                (_, Err(e)) => {
                    if !c.queue_waiting.is_empty() {
                        c.queue_waiting.remove(0);
                    }
                    let last = c.queue_waiting.is_empty();
                    c.queue_resync = true;
                    c.hint = Some(e.message());
                    queue_fix_choices(c);
                    queue_settle(c);
                    fx.extend(queue_flush(c, &project));
                    if last {
                        fx.extend(queue_resync(c, &sid));
                    }
                }
            }
        }
        Msg::QueueLoaded(sid, res) => {
            let Some(key) = chat_showing(state, &sid) else { return fx };
            let c = state.chat.get_mut(&key).expect("a chat that was just found");
            match res {
                Ok(view) => {
                    queue_take_view(c, view, true);
                    queue_fix_choices(c);
                    queue_settle(c);
                    let project = c.project.clone();
                    fx.extend(queue_maybe_pump(c, &project));
                }
                Err(e) => c.hint = Some(e.message()),
            }
        }
        Msg::QueueTaken(key, id) => {
            if chat_showing(state, &key).is_none() {
                return fx;
            }
            let project = chat_project(state, &key);
            let c = session_chat_mut(state, &key);
            let row = c.queue.iter().find(|q| q.id == id).cloned();
            c.queue.retain(|q| q.id != id);
            if c.queue_in_flight == Some(id) {
                c.queue_in_flight = None;
            }
            if let Some(row) = row {
                if sending_text(&c.items).is_some_and(|text| text == row.text) {
                    person_taken(&mut c.items);
                } else {
                    let sent_after = c.newest_held();
                    person_stands(&mut c.items, person_message(sent_after, row.text, row.attachments, false, None));
                }
            }
            queue_after_change(c);
            fx.extend(queue_maybe_pump(c, &project));
        }
        Msg::QueueSent(key, id, res) => {
            if chat_showing(state, &key).is_none() {
                return fx;
            }
            let project = chat_project(state, &key);
            let c = session_chat_mut(state, &key);
            match res {
                Ok(QueuedReply::Steered) => {
                    if taken_by_the_answer(c, id) {
                        queue_after_change(c);
                        fx.extend(queue_maybe_pump(c, &project));
                        fx.push(Effect::QueueLoad(key.clone()));
                    }
                }
                Ok(QueuedReply::Sent) => {
                    c.queue.retain(|q| q.id != id);
                    if c.queue_in_flight == Some(id) {
                        c.queue_in_flight = None;
                    }
                    queue_after_change(c);
                    if let Some(sid) = c.session_id.clone() {
                        fx.push(Effect::LoadSession(sid));
                    }
                }
                Ok(QueuedReply::Gone(view)) => {
                    c.queue.retain(|q| q.id != id);
                    if c.queue_in_flight == Some(id) {
                        c.queue_in_flight = None;
                    }
                    queue_take_view(c, *view, true);
                    queue_fix_choices(c);
                    queue_settle(c);
                    fx.extend(queue_maybe_pump(c, &project));
                }
                Err(e) => {
                    if c.queue_in_flight == Some(id) {
                        c.queue_in_flight = None;
                    }
                    c.queue_refused = true;
                    c.hint = Some(e.message());
                    queue_settle(c);
                }
            }
        }
        Msg::QueueSteered(key, id) => {
            if chat_showing(state, &key).is_none() {
                return fx;
            }
            let row = session_chat_mut(state, &key).queue.iter().find(|q| q.id == id).cloned();
            let Some(row) = row else { return fx };
            fx.extend(reduce(state, Msg::SendSteered(key.clone(), row.text, row.attachments)));
            let project = chat_project(state, &key);
            let c = session_chat_mut(state, &key);
            c.queue.retain(|q| q.id != id);
            if c.queue_in_flight == Some(id) {
                c.queue_in_flight = None;
            }
            queue_after_change(c);
            fx.extend(queue_maybe_pump(c, &project));
        }
        Msg::QueueGone(key, id, view) => {
            if chat_showing(state, &key).is_none() {
                return fx;
            }
            let project = chat_project(state, &key);
            let c = session_chat_mut(state, &key);
            c.queue.retain(|q| q.id != id);
            c.queue_in_flight = None;
            queue_take_view(c, *view, true);
            unstart(c);
            queue_fix_choices(c);
            queue_settle(c);
            fx.extend(queue_maybe_pump(c, &project));
        }
        Msg::QueueNeedsVision(key, id, code, message) => {
            if chat_showing(state, &key).is_none() {
                return fx;
            }
            let project = chat_project(state, &key);
            let model = session_chat_mut(state, &key).model.clone().unwrap_or_default();
            let c = session_chat_mut(state, &key);
            if let Some(row) = c.queue.iter().find(|q| q.id == id).cloned() {
                if c.draft.is_empty() {
                    c.draft = row.text.clone();
                }
                for attachment in &row.attachments {
                    c.attachments.restore(attachment);
                }
            }
            unstart(c);
            c.queue_in_flight = None;
            c.attachments.refused_no_vision(&code, &message, Some(&model));
            c.hint = None;
            take_back(c, &project, id, &mut fx);
        }
        _ => {}
    }
    fx
}
