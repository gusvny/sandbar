use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    match action {
        Msg::QueueChanged (..) | Msg::QueueLoaded (..) | Msg::QueueSent (..) | Msg::QueueTaken (..) | Msg::QueueSteered (..) | Msg::QueueGone (..) | Msg::QueueNeedsVision (..) => return apply_queue::apply(state, action),
        Msg::SetDraft(project, text) => state.chat_mut(&project).draft = text,
        Msg::SendDraft(project) => {
            let c = state.chat_mut(&project);
            let text = c.draft.trim().to_owned();
            if text.is_empty() {
                return fx;
            }
            let Some(sid) = c.session_id.clone() else {
                c.hint = Some(crate::strings::t("chat.pick_session").to_owned());
                return fx;
            };
            if c.attachments.uploading() {
                c.hint = Some(crate::strings::t("attach.keep_waiting").to_owned());
                return fx;
            }
            let attachments = c.attachments.ready_ids();
            c.draft.clear();
            c.hint = None;
            if c.turn.is_running() || c.streaming {
                c.queue_outbox.push(Outbox { text, attachments: attachments.clone() });
                c.queue_refused = false;
                fx.extend(queue_flush(c, &project));
                c.turn_started_ms = c.turn_started_ms.or_else(|| Some(now_ms()));
                c.streaming = c.turn.is_running();
                queue_settle(c);
                if !attachments.is_empty() {
                    c.attachments.sent();
                }
                return fx;
            }
            let next = c.turn.on(TurnEvent::Send(text));
            c.queue_prompt = false;
            fx.extend(start_turn(c, &sid, &project, next, attachments.clone()));
            c.streaming = c.turn.is_running();
            if !attachments.is_empty() {
                c.attachments.sent();
            }
        }
        Msg::QueueSelect(project, id) => {
            let c = state.chat_mut(&project);
            if c.queue.iter().any(|q| q.id == id) {
                c.queue_selected = Some(id);
            }
        }
        Msg::QueueBeginEdit(project, id) => {
            let c = state.chat_mut(&project);
            if c.queue_in_flight != Some(id) && c.queue.iter().any(|q| q.id == id) {
                c.queue_edit = Some(id);
                c.queue_selected = Some(id);
            }
        }
        Msg::QueueCancelEdit(project) => state.chat_mut(&project).queue_edit = None,
        Msg::QueueSaveEdit(project, text) => {
            let c = state.chat_mut(&project);
            let Some(id) = c.queue_edit.take() else { return fx };
            if c.queue_in_flight == Some(id) {
                return fx;
            }
            let text = text.trim().to_owned();
            if text.is_empty() {
                take_back(c, &project, id, &mut fx);
            } else if let Some(q) = c.queue.iter_mut().find(|q| q.id == id) {
                q.text = text.clone();
                c.queue_waiting.push(QueueChange::Edit { id, text });
                fx.extend(queue_flush(c, &project));
            }
        }
        Msg::QueueDelete(project, id) => {
            let c = state.chat_mut(&project);
            if c.queue_in_flight == Some(id) && c.turn.attached {
                return fx;
            }
            take_back(c, &project, id, &mut fx);
        }
        Msg::QueueMove(project, delta) => {
            let c = state.chat_mut(&project);
            let Some(id) = c.queue_selected.or_else(|| c.queue.first().map(|q| q.id)) else { return fx };
            if c.queue_in_flight == Some(id) {
                return fx;
            }
            let Some(from) = c.queue.iter().position(|q| q.id == id) else { return fx };
            let floor = queue_floor(c);
            let to = (from as i32 + delta).clamp(floor as i32, c.queue.len() as i32 - 1) as usize;
            if from != to {
                let row = c.queue.remove(from);
                c.queue.insert(to, row);
                c.queue_selected = Some(id);
                c.queue_refused = false;
                fx.extend(reorder(c, &project));
            }
        }
        Msg::QueuePostNow(project, id) => {
            let c = state.chat_mut(&project);
            if c.queue_in_flight == Some(id) {
                return fx;
            }
            let Some(from) = c.queue.iter().position(|q| q.id == id) else { return fx };
            let row = c.queue.remove(from);
            let floor = queue_floor(c).min(c.queue.len());
            c.queue.insert(floor, row);
            c.queue_selected = Some(id);
            c.queue_refused = false;
            fx.extend(reorder(c, &project));
            fx.extend(queue_maybe_pump(c, &project));
        }
        Msg::QueueClear(project) => {
            let c = state.chat_mut(&project);
            let in_flight = c.queue_in_flight.filter(|_| c.turn.attached);
            c.queue.retain(|q| Some(q.id) == in_flight);
            c.queue_in_flight = in_flight;
            c.queue_edit = None;
            c.queue_selected = in_flight;
            c.queue_outbox.truncate(usize::from(c.queue_busy));
            c.queue_waiting.clear();
            c.queue_resync = false;
            c.queue_waiting.push(QueueChange::Discard);
            queue_after_change(c);
            fx.extend(queue_flush(c, &project));
        }
        Msg::QueueSendRemaining(project) => {
            let c = state.chat_mut(&project);
            c.queue_refused = false;
            let Some(row) = c.queue.first().cloned().filter(|q| c.queue_in_flight != Some(q.id)) else { return fx };
            let Some(sid) = c.session_id.clone() else { return fx };
            c.queue_selected = c.queue.get(1).map(|q| q.id);
            let _ = c.turn.on(TurnEvent::Send(row.text.clone()));
            c.items.push(person_message(c.newest_held(), row.text.clone(), row.attachments.clone(), false, Some(Delivery::Sending)));
            c.queue_in_flight = Some(row.id);
            c.streaming = c.turn.is_running();
            queue_settle(c);
            fx.push(Effect::QueueStart(sid, project, row.id));
        }
        Msg::SendAgain(project, shown, text) => {
            let c = state.chat_mut(&project);
            let Some(at) = unsent_at(&c.items, shown, &text) else { return fx };
            let Some(ChatItem::User { text, attachments, .. }) = c.items.get(at) else { return fx };
            let (text, attachments) = (text.clone(), attachments.clone());
            if c.session_id.is_none() {
                c.hint = Some(crate::strings::t("chat.pick_session").to_owned());
                return fx;
            }
            if c.attachments.uploading() {
                c.hint = Some(crate::strings::t("attach.keep_waiting").to_owned());
                return fx;
            }
            c.items.remove(at);
            for id in &attachments {
                c.attachments.restore(id);
            }
            c.draft = text;
            fx.extend(reduce(state, Msg::SendDraft(project)));
        }
        Msg::UnsentDrop(project, shown, text) => {
            let c = state.chat_mut(&project);
            if let Some(at) = unsent_at(&c.items, shown, &text) {
                c.items.remove(at);
            }
        }
        Msg::QueueDiscardRemaining(project) => {
            let c = state.chat_mut(&project);
            c.queue.clear();
            c.queue_in_flight = None;
            c.queue_edit = None;
            c.queue_selected = None;
            c.queue_outbox.truncate(usize::from(c.queue_busy));
            c.queue_waiting.clear();
            c.queue_resync = false;
            c.queue_waiting.push(QueueChange::Discard);
            queue_after_change(c);
            fx.extend(queue_flush(c, &project));
        }
        Msg::PasteImage(project, name, media_type, data) => {
            let c = state.chat_mut(&project);
            let n = c.attachments.items.len();
            if let Err(e) = c.attachments.pasted(crate::attach::Paste { name: name.clone(), media_type, data: data.clone() }) {
                c.hint = Some(e);
                return fx;
            }
            let _ = n;
            let Some(sid) = c.session_id.clone() else {
                c.attachments.items.clear();
                c.hint = Some(crate::strings::t("chat.pick_session").to_owned());
                return fx;
            };
            fx.push(Effect::UploadAttachment(sid, project, name, media_type, data));
        }
        Msg::AttachmentUploaded(key, name, res) => {
            session_chat_mut(state, &key).attachments.uploaded(&name, res);
            if !session_chat_mut(state, &key).attachments.uploading() {
                let held = state.pending_say.clone();
                if let Some(text) = held {
                    state.pending_say = None;
                    let project = chat_project(state, &key);
                    session_chat_mut(state, &key).draft = text;
                    if state.chat_key(&project).as_deref() == Some(key.as_str()) {
                        fx.extend(reduce(state, Msg::SendDraft(project)));
                    }
                }
            }
        }
        Msg::RemoveAttachment(project, id) => {
            if let Some(sid) = state.chat(&project).session_id.clone() {
                if let Some(attachment) = state.chat_mut(&project).attachments.remove(&id) {
                    fx.push(Effect::DeleteAttachment(sid, attachment));
                }
            }
        }
        Msg::RemoveFailedAttachment(project, name) => {
            state.chat_mut(&project).attachments.remove_failed(&name);
            let key = state.chat_key(&project);
            if let Some(c) = key.as_ref().and_then(|k| state.chat.get(k)) {
                if c.attachments.items.is_empty() && c.hint.as_deref().is_some_and(|h| h == crate::strings::t("attach.failed")) {
                    state.chat_mut(&project).hint = None;
                }
            }
        }
        Msg::AttachmentRemoved(_, _, res) => {
            if let Err(e) = res {
                state.notice = Some(Notice { text: e.to_string() });
            }
        }
        Msg::SwitchForVision(project) => {
            let c = state.chat(&project);
            let Some(sid) = c.session_id.clone() else { return fx };
            let Some(m) = crate::models::choices(&c.models_available, &state.models, c.model.as_deref()).into_iter().find(|m| m.vision) else { return fx };
            let model = m.id.clone();
            fx.extend(reduce(state, Msg::SetModel(sid, model)));
        }
        Msg::SendNeedsVision(key, code, message) => {
            let model = session_chat_mut(state, &key).model.clone().unwrap_or_default();
            let c = session_chat_mut(state, &key);
            if matches!(c.items.last(), Some(ChatItem::Assistant { parts, .. }) if assistant_is_blank(parts)) {
                c.items.pop();
            }
            if let Some(ChatItem::User { text, attachments, .. }) = c.items.last().cloned() {
                if !attachments.is_empty() {
                    c.items.pop();
                    if c.draft.is_empty() {
                        c.draft = text;
                    }
                    for id in attachments {
                        c.attachments.restore(&id);
                    }
                } else {
                    person_not_sent(&mut c.items, message.clone());
                }
            }
            c.attachments.refused_no_vision(&code, &message, Some(&model));
            c.turn.on(TurnEvent::StreamEnded);
            c.streaming = false;
            c.turn_started_ms = None;
            c.hint = None;
        }
        Msg::TurnStarted(key) => {
            let project = chat_project(state, &key);
            let c = session_chat_mut(state, &key);
            c.stream_opened = false;
            c.stream_dropped = false;
            c.turn.on(TurnEvent::TurnStarted);
            c.streaming = true;
            c.queue_prompt = false;
            c.turn_started_ms = Some(now_ms());
            c.turn_error = None;
            c.turn_full = false;
            c.live_watermark = c.settled_watermark();
            c.turn_start_watermark = c.live_watermark;
            c.tail_refresh_left = super::chat::TAIL_REFRESH_LIMIT;
            c.tail_refresh_pending = false;
            c.items.push(ChatItem::Assistant { id: None, at: chrono::Local::now().to_rfc3339(), parts: Vec::new(), status: None, usage: None, turns: None, live: true, meter: None });
            fx.extend(queue_maybe_pump(c, &project));
        }
        Msg::SendSteered(key, text, attachments) => {
            let c = session_chat_mut(state, &key);
            if matches!(c.items.last(), Some(ChatItem::Assistant { parts, live: true, .. }) if parts.is_empty()) {
                c.items.pop();
            }
            let mut marked = false;
            for item in c.items.iter_mut().rev() {
                if let ChatItem::User { text: t, steered, .. } = item {
                    if t == &text && !*steered {
                        *steered = true;
                        marked = true;
                        break;
                    }
                }
            }
            if !marked {
                c.items.push(person_message(c.newest_held(), text, attachments, true, None));
            }
            person_taken(&mut c.items);
            if c.turn.phase == Phase::Idle {
                c.turn.on(TurnEvent::TurnStarted);
            }
            c.turn.attached = false;
            c.turn_started_ms = None;
            c.streaming = c.turn.is_running();
        }
        Msg::ChatEvent(key, ev) => {
            let project = chat_project(state, &key);
            let auto_expand = state.chat_wants_expand;
            let c = session_chat_mut(state, &key);
            if matches!(&ev, StreamEvent::Session(_)) {
                return fx;
            }
            if let StreamEvent::Context(context) = ev {
                c.context = Some(context);
                return fx;
            }
            person_taken(&mut c.items);
            c.stream_opened = true;
            if matches!(ev, StreamEvent::Opened) {
                return fx;
            }
            if let StreamEvent::Steered(text) | StreamEvent::Queued(text) = ev {
                c.turn.on(TurnEvent::Steered);
                let owed = c.queue_owed.iter().position(|t| t == &text);
                if let Some(at) = owed {
                    c.queue_owed.remove(at);
                }
                let taken = if owed.is_some() {
                    None
                } else {
                    match c.queue_in_flight.take() {
                        Some(id) => c.queue.iter().position(|q| q.id == id).map(|pos| c.queue.remove(pos)),
                        None => c.queue.iter().position(|q| q.text == text).map(|pos| c.queue.remove(pos)),
                    }
                };
                if let Some(row) = taken {
                    let sent_after = c.newest_held();
                    person_stands(&mut c.items, person_message(sent_after, row.text, row.attachments, true, None));
                    queue_after_change(c);
                }
                c.streaming = c.turn.is_running();
                fx.extend(queue_maybe_pump(c, &project));
                return fx;
            }
            let reuse_last = matches!(ev, StreamEvent::Done(_)) && matches!(c.items.last(), Some(ChatItem::Assistant { .. }));
            let done_after_user = matches!(ev, StreamEvent::Done(_))
                && matches!(c.items.last(), Some(ChatItem::User { .. }))
                && c.items.len() >= 2
                && matches!(c.items.get(c.items.len() - 2), Some(ChatItem::Assistant { .. }));
            if !reuse_last && !done_after_user && !matches!(c.items.last(), Some(ChatItem::Assistant { live: true, .. })) {
                if !c.items.iter().any(|item| matches!(item, ChatItem::Assistant { id: None, .. })) {
                    c.live_watermark = c.settled_watermark();
                }
                c.items.push(ChatItem::Assistant { id: None, at: chrono::Local::now().to_rfc3339(), parts: Vec::new(), status: None, usage: None, turns: None, live: true, meter: None });
            }
            let target = if done_after_user { c.items.len() - 2 } else { c.items.len() - 1 };
            let Some(ChatItem::Assistant { parts, status, usage, turns, live, meter, .. }) = c.items.get_mut(target) else { return fx };
            match ev {
                StreamEvent::Text(t) => match parts.last_mut() {
                    Some(AssistantPart::Text(text)) => text.push_str(&t),
                    _ => parts.push(AssistantPart::Text(t)),
                },
                StreamEvent::Thinking(t) => match parts.last_mut() {
                    Some(AssistantPart::Thinking(thinking)) => thinking.push_str(&t),
                    _ => parts.push(AssistantPart::Thinking(t)),
                },
                StreamEvent::Attachment(file) => {
                    c.sent.insert(file.id.clone(), file.clone());
                    files_push(parts, file);
                }
                StreamEvent::Tool { phase, name, summary, description, arguments } => {
                    let now = now_ms();
                    if phase == "start" {
                        let mut row = match arguments {
                            Some(arguments) => ToolRow::from_arguments(name, Some(&arguments), now),
                            None => ToolRow::start(name, summary, now),
                        }
                        .with_headline(description);
                        row.expanded = auto_expand;
                        parts.push(AssistantPart::Tool(row));
                    } else if let Some(row) = parts.iter_mut().rev().filter_map(|p| match p { AssistantPart::Tool(t) => Some(t), _ => None }).find(|r| r.name == name && !r.ended()) {
                        row.finish(&summary, now);
                    } else {
                        let mut row = ToolRow::start(name, summary.clone(), now);
                        row.finish(&summary, now);
                        parts.push(AssistantPart::Tool(row));
                    }
                }
                StreamEvent::Session(_) | StreamEvent::Opened | StreamEvent::Context(_) | StreamEvent::Steered(_) | StreamEvent::Queued(_) => {}
                StreamEvent::Job { id, phase, summary, started_ms } => {
                    let name = format!("job {id}");
                    let started = if started_ms > 0 { started_ms } else { now_ms() };
                    if phase == "start" {
                        let mut row = ToolRow::start(name, summary, started);
                        row.expanded = auto_expand;
                        parts.push(AssistantPart::Tool(row));
                    } else if let Some(row) = parts.iter_mut().rev().filter_map(|p| match p { AssistantPart::Tool(t) => Some(t), _ => None }).find(|r| r.name == name && !r.ended()) {
                        row.finish(&summary, now_ms());
                        row.failed |= crate::toolrow::job_end_failed(&summary);
                    } else {
                        let mut row = ToolRow::start(name, summary.clone(), started);
                        row.finish(&summary, now_ms());
                        row.failed |= crate::toolrow::job_end_failed(&summary);
                        parts.push(AssistantPart::Tool(row));
                    }
                }
                StreamEvent::Done(v) => {
                    *status = v.get("status").and_then(Value::as_str).map(str::to_owned);
                    *usage = v.get("usage").cloned();
                    *turns = v.get("turns").and_then(Value::as_i64);
                    *meter = meter_line(v.get("meter"));
                    *live = false;
                    if let Some(context) = v.get("context").and_then(|c| serde_json::from_value(c.clone()).ok()) {
                        c.context = Some(context);
                    }
                    if status.as_deref() == Some("error") {
                        c.turn_error = Some(v.get("error").and_then(Value::as_str).unwrap_or("").to_owned());
                        c.turn_full = false;
                    }
                    if status.as_deref() == Some("context_full") {
                        c.turn_error = Some(v.get("error").and_then(Value::as_str).unwrap_or("").to_owned());
                        c.turn_full = true;
                    }
                    if status.as_deref() == Some("done") && parts.iter().all(|p| match p {
                        AssistantPart::Text(t) => t.is_empty(),
                        AssistantPart::Thinking(t) => t.is_empty(),
                        AssistantPart::Tool(_) | AssistantPart::Files(_) => false,
                    }) {
                        c.items.pop();
                    }
                    c.streaming = false;
                    fx.extend(turn_ended(state, &key));
                }
                StreamEvent::Error(e) => {
                    *status = Some("error".into());
                    c.turn_error = Some(e);
                    c.turn_full = false;
                    *live = false;
                    c.streaming = false;
                    fx.extend(turn_ended(state, &key));
                }
            }
        }
        Msg::StreamFailed(key, e) => {
            let c = session_chat_mut(state, &key);
            let detached_running = c.stream_opened && c.turn.is_running() && !matches!(e, ApiError::Refused { .. });
            let held = c.queue_in_flight.and_then(|id| c.queue.iter().find(|q| q.id == id)).map(|q| q.text.clone());
            let on_its_way = sending_text(&c.items);
            match on_its_way {
                Some(text) if held.as_deref() == Some(text.as_str()) => {
                    person_withdrawn(&mut c.items);
                }
                Some(_) if !detached_running => {
                    person_not_sent(&mut c.items, e.message());
                }
                _ => {}
            }
            c.stream_opened = false;
            if detached_running {
                let sid = c.session_id.clone();
                c.turn.attached = false;
                if c.turn.phase == Phase::Stopping {
                    c.turn.on(TurnEvent::StreamEnded);
                }
                c.streaming = c.turn.is_running();
                c.stream_dropped = c.streaming;
                c.turn_error = None;
                c.turn_full = false;
                if let Some(sid) = sid {
                    fx.push(Effect::LoadSession(sid));
                }
            } else {
                c.stream_dropped = false;
                c.streaming = false;
                if let Some(ChatItem::Assistant { live, status, .. }) = c.items.iter_mut().rev().find(|item| matches!(item, ChatItem::Assistant { .. })) {
                    *live = false;
                    *status = Some("error".into());
                }
                if c.turn_error.is_none() {
                    c.turn_error = Some(e.to_string());
                }
                c.turn_full = false;
                fx.extend(turn_ended(state, &key));
            }
        }
        Msg::DismissTurnError(project) => {
            let c = state.chat_mut(&project);
            c.turn_error = None;
            c.turn_full = false;
        }
        Msg::TurnStopped(res) => {
            let ok = res.is_ok();
            if let Err(e) = res {
                state.notice = Some(Notice { text: e.to_string() });
            }
            let Some((key, sid)) = state.chat.iter().find(|(_, c)| c.turn.phase == Phase::Stopping).map(|(k, c)| (k.clone(), c.session_id.clone().unwrap_or_default())) else { return fx };
            let project = chat_project(state, &key);
            let c = state.chat.get_mut(&key).expect("a chat that was just found");
            let next = c.turn.on(TurnEvent::StopAnswered(ok));
            c.streaming = c.turn.is_running();
            if !c.streaming {
                c.stream_dropped = false;
                queue_settle(c);
                if c.queue_in_flight.is_some() {
                    fx.push(Effect::LoadSession(sid.clone()));
                }
            }
            fx.extend(start_turn(c, &sid, &project, next, Vec::new()));
        }
        Msg::StopTurn(project) => {
            let c = state.chat_mut(&project);
            let sid = c.session_id.clone();
            if c.turn.on(TurnEvent::StopAsked) == vec![Next::Stop] {
                c.streaming = true;
                if let Some(sid) = sid {
                    fx.push(Effect::StopTurn(sid));
                }
            }
        }
        Msg::ToggleTool(project, i, j) => {
            let c = state.chat_mut(&project);
            if let Some(ChatItem::Assistant { parts, .. }) = c.items.get_mut(i) {
                if let Some(row) = assistant_tool_mut(parts, j) {
                    row.expanded = !row.expanded;
                }
            }
        }
        Msg::ToggleToolGroup(project, i, group) => {
            let c = state.chat_mut(&project);
            let open = c.expanded_tool_groups.contains(&(i, group));
            if open {
                c.expanded_tool_groups.remove(&(i, group));
                c.collapsed_tool_groups.insert((i, group));
            } else {
                c.collapsed_tool_groups.remove(&(i, group));
                c.expanded_tool_groups.insert((i, group));
            }
        }
        Msg::ToggleEarlierSteps(project, i) => {
            let c = state.chat_mut(&project);
            if !c.expanded_earlier_steps.remove(&i) {
                c.expanded_earlier_steps.insert(i);
            }
        }
        Msg::ToggleSessionStrip(project) => {
            let c = state.chat_mut(&project);
            c.strip_folded = !c.strip_folded;
        }
        Msg::SelectBlock(project, block) => state.chat_mut(&project).selected_block = block,
        Msg::ToggleUsage(project, i) => {
            let c = state.chat_mut(&project);
            if !c.expanded_details.remove(&i) {
                c.expanded_details.insert(i);
            }
        }
        _ => {}
    }
    fx
}
