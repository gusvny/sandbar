use super::*;

const ROWS_UNDER_HEAD: f32 = 20. + 20.;

fn fingerprint(items: &[ChatItem]) -> u64 {
    let mut h: u64 = items.len() as u64;
    for item in items {
        match item {
            ChatItem::User { text, .. } => h = h.wrapping_mul(31).wrapping_add(text.len() as u64),
            ChatItem::Reminder { text, source, .. } => {
                h = h.wrapping_mul(31).wrapping_add((text.len() + source.kind.len() + source.subscription.len() + source.condition.len() + source.coalesced as usize) as u64)
            }
            ChatItem::Assistant { parts, live, .. } => {
                for part in parts {
                    match part {
                        AssistantPart::Text(text) => h = h.wrapping_mul(31).wrapping_add(text.len() as u64),
                        AssistantPart::Thinking(thinking) => h = h.wrapping_mul(31).wrapping_add(thinking.len() as u64),
                        AssistantPart::Tool(tool) => {
                            h = h.wrapping_mul(31).wrapping_add(tool.arg.len() as u64);
                            h = h.wrapping_mul(31).wrapping_add(tool.result.as_ref().map_or(0, |r| r.len()) as u64 + tool.ended_ms.map_or(0, |e| e as u64));
                        }
                        AssistantPart::Files(files) => {
                            for f in files {
                                h = h.wrapping_mul(31).wrapping_add(f.id.len() as u64 + f.name.len() as u64 + f.path.len() as u64);
                            }
                        }
                    }
                }
                if *live { h = h.wrapping_add(1); }
            }
            ChatItem::Gap { missing, before } => h = h.wrapping_mul(31).wrapping_add(*missing as u64).wrapping_add(*before as u64),
        }
    }
    h
}

pub(super) fn items(app: &mut Shell, project: &str, chat: &ChatState, t: &Theme, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let pictures_key = app.state.chat_key(project).unwrap_or_else(|| project.to_owned());
    let sent_pictures = super::attachments::held(app, &pictures_key, &chat.items, cx);
    let items: &[ChatItem] = &chat.items;
    let n = items.len();
    let fp = fingerprint(items);
    let chat_key = chat.session_id.clone().unwrap_or_else(|| project.to_owned());
    let heights = app.heights_for(&chat_key);
    let header_measure = app.header_for(&chat_key);
    let same_chat = app.chat_for.as_ref() == Some(&(project.to_owned(), chat.session_id.clone()));
    let keys = crate::state::item_keys(items);
    let (edits, rows_before) = {
        let drawn = app.keys_for(&chat_key);
        let rows_before = drawn.len();
        let edits = crate::viewport::item_edits(drawn, &keys);
        *drawn = keys.clone();
        (edits, rows_before)
    };
    if !edits.is_empty() {
        heights.borrow_mut().apply(&edits);
    }
    let frame_edits: &[crate::viewport::RowEdit] = if same_chat { &edits } else { &[] };
    let added_above = frame_edits.iter().any(|edit| edit.added > 0) && !frame_edits.iter().any(|edit| edit.added > 0 && edit.at + edit.removed >= rows_before);
    let last_hash = items.last().map(crate::selection::item_hash).unwrap_or(0);
    let (doc, doc_version) = {
        let mut cached = app.chat_doc.borrow_mut();
        match cached.as_mut() {
            Some(c) if c.session == chat.session_id && c.items == n && c.keys == keys && c.last == last_hash => (c.doc.clone(), c.version),
            Some(c) if c.session == chat.session_id && c.items == n && c.keys == keys => {
                c.last = last_hash;
                c.version = fp;
                crate::selection::update_item(&mut c.doc.borrow_mut(), items, n.saturating_sub(1), Some(&chat.markdown));
                (c.doc.clone(), c.version)
            }
            _ => {
                let doc = std::rc::Rc::new(std::cell::RefCell::new(crate::selection::document_with(items, Some(&chat.markdown))));
                *cached = Some(crate::ui::app::DocCache { session: chat.session_id.clone(), items: n, keys: keys.clone(), last: last_hash, version: fp, doc: doc.clone() });
                (doc, fp)
            }
        }
    };
    let lh = 22.0f32;
    let (_, below) = app.chat_scroll.logical_scroll_bottom();
    let dist = f32::from(below).max(0.0);
    let pad = BOTTOM_AIR;
    let viewport = app.chat_scroll.bounds().size;
    let moved = pad != app.chat_pad || viewport != app.chat_viewport;
    let viewport_grew = f32::from(viewport.height) > f32::from(app.chat_viewport.height) + 0.5;
    let extent_before = f32::from(app.chat_scroll.max_offset().height) + f32::from(app.chat_viewport.height);
    app.chat_pad = pad;
    app.chat_viewport = viewport;
    let dragging = app.selection.borrow().dragging;
    if !same_chat {
        header_measure.set(0.);
        app.chat_header_init = true;
    }
    let header_rows = chat.notices.len() + usize::from(chat.older_line().is_some());
    let measured_header = header_measure.get();
    let header_delta = if app.chat_header_init || measured_header <= 0. {
        app.chat_header_placed = measured_header;
        app.chat_header_init = measured_header <= 0.;
        app.chat_header_rows = header_rows;
        0.
    } else if header_rows == app.chat_header_rows {
        let delta = measured_header - app.chat_header_placed;
        app.chat_header_placed = measured_header;
        delta
    } else {
        let estimate = measured_header + (header_rows as f32 - app.chat_header_rows as f32) * HEADER_LINE;
        let delta = estimate - app.chat_header_placed;
        app.chat_header_placed = estimate;
        app.chat_header_rows = header_rows;
        delta
    };
    let pin = if same_chat && app.chat_pin > 0 {
        app.chat_pin -= 1;
        true
    } else {
        if !same_chat {
            app.chat_pin = 0;
        }
        false
    };
    let jump = app.chat_jump.take();
    let jumping = jump.is_some();
    let at_top = (-f32::from(app.chat_scroll.offset().y)).max(0.);
    let anchor = if same_chat && (pin || !app.chat_follow.following || dragging) {
        jump.or_else(|| Anchor::capture(&app.chat_laid, at_top, false))
    } else {
        None
    }.map(|a| a.after_edits(frame_edits));
    let follow_top = if same_chat && !pin && !jumping && !dragging && app.chat_follow.following {
        Anchor::capture(&app.chat_laid, at_top, false)
    } else {
        None
    }.map(|a| a.after_edits(frame_edits));
    let mut laid = std::mem::take(&mut app.chat_laid);
    laid.apply(frame_edits);
    if !frame_edits.is_empty() {
        app.chat_hold = app.chat_hold.map(|a| a.after_edits(frame_edits));
    }
    let list_w = f32::from(app.chat_scroll.bounds().size.width);
    let viewport_h = f32::from(viewport.height);
    let last_assistant = items.iter().rposition(|item| matches!(item, ChatItem::Assistant { .. }));
    let error_under_turn = last_assistant.is_some_and(|k| matches!(&items[k], ChatItem::Assistant { status: Some(s), .. } if s.as_str() == "error"));
    let foot_error = chat.turn_error.is_some() && !error_under_turn;
    let rows = n + usize::from(foot_error);
    heights.borrow_mut().prepare(rows, list_w);
    app.chat_laid = heights.borrow().clone();
    let rows_total = heights.borrow().total();
    let rows_delta = rows_total - app.chat_total;
    let grew = rows_delta.abs() >= 0.5 || n != app.chat_rows;
    app.chat_total = rows_total;
    app.chat_rows = n;
    let last_live = items.iter().rev().find_map(|item| match item {
        ChatItem::Assistant { live, .. } => Some(*live),
        _ => None,
    }).unwrap_or(false);
    let ended = app.chat_live && !last_live;
    app.chat_live = last_live;
    let shape_moved = heights.borrow().shrank_since(&laid) || viewport_grew;
    let without_air = extent_before + rows_delta;
    let keepable = |anchor: Option<Anchor>| anchor.map(|a| a.correct_in(&laid, &heights.borrow()) + header_delta).filter(|top| top + viewport_h - without_air <= 0.5 || shape_moved);
    let holding = keepable(app.chat_hold).is_some();
    let following_top = keepable(follow_top).is_some();
    let mut to_bottom = false;
    let mut keep_top = false;
    let mut restore_top = None;
    if same_chat && !frame_edits.is_empty() {
        let c = app.state.chat_mut(project);
        c.selected_block = c.selected_block.and_then(|b| crate::viewport::remap_block(b, frame_edits));
    }
    if app.chat_for.as_ref() != Some(&(project.to_owned(), chat.session_id.clone())) {
        app.chat_for = Some((project.to_owned(), chat.session_id.clone()));
        app.chat_fp = fp;
        app.chat_hold = None;
        app.selection.borrow_mut().clear();
        match chat.reader {
            Some(reader) => {
                app.chat_follow = Follow { following: reader.following, unseen: reader.unseen };
                if reader.following {
                    app.chat_follow.jump_to_bottom();
                    app.chat_scroll.scroll_to_bottom();
                    to_bottom = true;
                } else {
                    restore_top = Some(reader.top.max(0.).min((rows_total - viewport_h).max(0.)));
                }
            }
            None => {
                let _ = app.chat_follow.jump_to_bottom();
                app.chat_scroll.scroll_to_bottom();
                to_bottom = true;
            }
        }
    } else if fp != app.chat_fp {
        app.chat_fp = fp;
        if !pin && !dragging {
            if added_above && !app.chat_follow.following {
                app.chat_follow.unseen = false;
            } else if app.chat_follow.following && ended && following_top {
                keep_top = true;
                app.chat_hold = follow_top;
            } else if app.chat_follow.on_new_content() == ListMove::ToBottom {
                app.chat_hold = None;
                app.chat_scroll.scroll_to_bottom();
                to_bottom = true;
            }
        }
    } else if moved {
        if !pin && app.chat_follow.following && !dragging {
            if holding && viewport_grew {
                keep_top = true;
            } else {
                app.chat_hold = None;
                app.chat_scroll.scroll_to_bottom();
                to_bottom = true;
            }
        }
    } else if grew && app.chat_follow.following && !dragging && !pin {
        if holding {
            keep_top = true;
        } else {
            app.chat_hold = None;
            app.chat_scroll.scroll_to_bottom();
            to_bottom = true;
        }
    } else if !jumping && !pin {
        app.chat_follow.on_settled_frame(dist, lh);
        app.chat_hold = None;
    }
    let anchored_top = if to_bottom {
        None
    } else {
        let kept = if keep_top { app.chat_hold.or(follow_top) } else { anchor };
        restore_top.or_else(|| kept.map(|a| a.correct_in(&laid, &heights.borrow()) + header_delta))
    };
    let scroll_top = if to_bottom {
        (rows_total - viewport_h).max(0.)
    } else {
        anchored_top.unwrap_or_else(|| (-f32::from(app.chat_scroll.offset().y)).max(0.))
    };
    let deficit = scroll_top + viewport_h - without_air;
    let rows_top = if to_bottom { scroll_top } else { (scroll_top - ROWS_UNDER_HEAD - measured_header.max(0.)).max(0.) };
    let foot_air = if to_bottom || !same_chat {
        0.
    } else {
        (app.chat_air + if shape_moved { deficit } else { deficit.min(0.) }).clamp(0., viewport_h.max(0.))
    };
    app.chat_air = foot_air;
    {
        let c = app.state.chat_mut(project);
        c.reader = Some(Reader { top: scroll_top.max(0.), following: app.chat_follow.following, unseen: app.chat_follow.unseen });
    }
    let row_tops = {
        let table = heights.borrow();
        let win = crate::viewport::window(&table, rows_top, viewport_h, crate::viewport::OVERSCAN_SCREENS);
        let offsets = table.offsets(win.end);
        (win.start..win.end).map(|i| (i, offsets[i])).collect::<Vec<_>>()
    };
    app.selection.borrow_mut().begin_frame();
    app.selection.borrow_mut().set_transcript_document(doc.clone(), doc_version, frame_edits);
    app.live_frames.borrow_mut().clear();
    app.live_pill.set(None);
    let workspace = app.state.selected_project().map(|p| p.workspace.clone()).unwrap_or_default();
    let kept = crate::ui::live::kept(&app.live_pages, fp, project, chat.session_id.clone(), &items, std::path::Path::new(&workspace), &chat.markdown);
    let drawing = crate::ui::live::Drawing { blocks: &kept.blocks, state: &app.state.live, frames: &app.live_frames };
    let mut drawn = Vec::new();
    let title: SharedString = app.state.sessions.get(project)
        .and_then(|ss| ss.iter().find(|s| chat.session_id.as_deref() == Some(s.id.as_str())))
        .and_then(|s| s.title.clone().filter(|t| !t.is_empty()))
        .unwrap_or_else(|| strings::t("session.untitled").to_owned()).into();
    let now = now_ms();
    let all_tasks = app.state.tasks.get(project).cloned().unwrap_or_default();
    let session_tasks = chat.session_id.as_deref().map(|sid| tasklist::session_tasks(&all_tasks, sid, chat.tasks_created.as_deref())).unwrap_or_default();
    let mut first_open_turn: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (idx, item) in items.iter().enumerate() {
        if let ChatItem::Assistant { parts, .. } = item {
            for part in parts {
                if let AssistantPart::Tool(tool) = part {
                    if let Some(opened) = call_opened_task(tool, &session_tasks) {
                        first_open_turn.entry(opened.id).or_insert(idx);
                    }
                }
            }
        }
    }
    let paired: std::collections::BTreeSet<String> = first_open_turn.keys().cloned().collect();
    let mut foot: std::collections::BTreeMap<usize, Vec<(String, String)>> = std::collections::BTreeMap::new();
    for task in &session_tasks {
        if paired.contains(&task.id) {
            continue;
        }
        let created = chrono::DateTime::parse_from_rfc3339(&task.created_at).map(|t| t.timestamp_millis()).ok();
        let mut chosen = None;
        if let Some(created) = created {
            for (idx, item) in items.iter().enumerate() {
                if let ChatItem::Assistant { at, .. } = item {
                    if chrono::DateTime::parse_from_rfc3339(at).map(|t| t.timestamp_millis()).ok().is_some_and(|a| a <= created) {
                        chosen = Some(idx);
                    }
                }
            }
        }
        let chosen = chosen.or_else(|| items.iter().position(|item| matches!(item, ChatItem::Assistant { .. })));
        if let Some(idx) = chosen {
            foot.entry(idx).or_default().push((task.id.clone(), task.title.clone()));
        }
    }
    let unseen = app.chat_follow.unseen;
    let weak = cx.weak_entity();
    let built = app.rows_built.clone();
    built.set(0);
    let asked = app.frame_requests.clone();
    let app_scroll = app.chat_scroll.clone();
    let built_at = scroll_top;
    let project_wheel = project.to_owned();
    let list = div()
        .id("chat-list")
        .debug_selector(|| "chat-list".to_owned())
        .size_full()
        .scrollbar_width(px(SCROLLBAR_GUTTER))
        .overflow_y_scroll()
        .track_scroll(&app.chat_scroll)
        .on_scroll_wheel(cx.listener(move |this, ev: &ScrollWheelEvent, _, cx| {
            let dy = match ev.delta {
                ScrollDelta::Pixels(p) => f32::from(p.y),
                ScrollDelta::Lines(l) => l.y * 24.0,
            };
            let intent = scroll_intent(dy);
            if intent != ScrollIntent::None {
                let (_, below) = this.chat_scroll.logical_scroll_bottom();
                this.chat_follow.on_user_scroll(intent, f32::from(below).max(0.0), 22.0);
            }
            if intent == ScrollIntent::Up {
                let at_top = (-f32::from(this.chat_scroll.offset().y)).max(0.);
                let older = this.state.chat_key(&project_wheel).and_then(|k| this.state.chat.get(&k)).map(|c| (c.older_count, c.older_loading)).unwrap_or((0, false));
                if at_top <= 0.5 && older.0 > 0 && !older.1 {
                    this.dispatch(Msg::LoadOlderChat(project_wheel.clone()), cx);
                }
            }
        }))
        .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
            let hit = this.selection.borrow().hit(e.position);
            if let Some(point) = hit {
                this.selection.borrow_mut().begin(point);
                cx.notify();
            }
        }))
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            let dragging = this.selection.borrow().dragging;
            if !dragging {
                return;
            }
            let hit = this.selection.borrow().hit(e.position);
            if let Some(point) = hit {
                this.selection.borrow_mut().extend(point);
                cx.notify();
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
            this.selection.borrow_mut().end();
            cx.notify();
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
            this.selection.borrow_mut().end();
            cx.notify();
        }))
        .child(
            div().w_full().min_w_0().pl(px(GUTTER_LEFT)).pr(px(GUTTER_RIGHT - SCROLLBAR_GUTTER)).pt(px(20.)).pb(px(pad)).child(
                column_box()
                    .debug_selector(|| "chat-column".to_owned())
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .child({
                        let header = header_measure.clone();
                        let asked = asked.clone();
                        div()
                            .debug_selector(|| "chat-head".to_owned())
                            .relative()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(20.))
                            .children(session_strip(app, project, chat, t, cx))
                            .children(chat.older_line().map(|line| older_row(line, project, t, cx)))
                            .child(muted(strings::t("chat.today"), t).text_size(px(12.)))
                            .children(chat.notices.iter().map(|(at, text)| system_notice(at, text, t)))
                            .children(chat.hint.as_ref().map(|h| wrap_label(h.clone(), px_size(13.), t.muted)))
                            .children((n == 0 && chat.hint.is_none()).then(|| wrap_label(strings::t("chat.pick_session"), px_size(13.), t.muted)))
                            .child(
                                canvas(
                                    move |bounds, window, _| {
                                        let h = f32::from(bounds.size.height);
                                        if (header.get() - h).abs() >= 0.5 {
                                            header.set(h);
                                            asked.set(asked.get() + 1);
                                            window.request_animation_frame();
                                        }
                                    },
                                    |_, _, _, _| (),
                                )
                                .absolute()
                                .inset_0(),
                            )
                    })
                    .child(
                        div().debug_selector(|| "chat-rows".to_owned()).relative().w_full().min_w_0().h(px(rows_total + app.chat_air))
                            .children(row_tops.iter().map(|(i, top)| {
                                let i = *i;
                                let top = *top;
                                built.set(built.get() + 1);
                                let contents: AnyElement = match items.get(i) {
                        None => turn_error_row(project, i, chat.turn_error.as_deref().unwrap_or_default(), chat.turn_full, t, cx),
                        Some(item) => match item {
                        ChatItem::User { at, text, attachments, steered, delivery, .. } => {
                            let bubble = div().debug_selector(move || format!("user-bubble-{i}")).max_w(px(BUBBLE_MAX)).min_w_0().px(px(BUBBLE_PAD_X)).py(px(9.)).rounded(px(14.)).bg(t.user_bubble).text_color(white()).text_size(px(14.))
                                .children((!attachments.is_empty()).then(|| {
                                    let mut thumbs = div().flex().flex_wrap().gap_1();
                                    for id in attachments {
                                        drawn.push(id.clone());
                                        if let Some(image) = app.pictures.held(&pictures_key, id, crate::pictures::BUBBLE_HEIGHT) {
                                            thumbs = thumbs.child(sized_thumb(image, 96.));
                                        } else if let Some((name, bytes)) = chat.attachments.sent_names.get(id) {
                                            thumbs = thumbs.child(div().h(px(28.)).px_2().flex().items_center().gap_1().rounded_md().bg(black().opacity(0.18)).child(label(name.clone(), px(12.), white())).child(label(crate::attach::size_words(*bytes), px(12.), white().opacity(0.7))));
                                        }
                                    }
                                    thumbs
                                }))
                                .children((!text.is_empty()).then(|| {
                                    let inner = wrap_label(text.clone(), px_size(14.), white().into());
                                    let inner = match doc.borrow().first_block(i, 0) {
                                        Some(block) => crate::ui::selection::selectable(&app.selection, block, text.clone(), 14., 21., inner),
                                        None => inner.into_any_element(),
                                    };
                                    div().when(!attachments.is_empty(), |d| d.mt(px(8.))).child(inner)
                                }));
                            let head = person_head(at, *steered, delivery.as_ref(), t);
                            let unsent = unsent_row(project, i, text, delivery.as_ref(), t, cx);
                            copyable(app, &weak, Block::User(i), Some(text), chat.selected_block, CopyPlace::Aside, move |badge| {
                                div().min_w_0().flex().flex_col().gap(px(8.)).child(head).child(
                                    div().min_w_0().mr(px(crate::ui::markdown::COPY_ROOM)).child(
                                        div().relative().w_full().min_w_0().flex().justify_end().child(bubble).children(badge),
                                    ),
                                )
                                .children(unsent)
                                .into_any_element()
                            })
                        }
                        ChatItem::Reminder { at, text, source, .. } => reminder_row(i, at, text, source, t),
                        ChatItem::Gap { missing, before } => gap_row(i, chat.gap_line(*before, *missing), project, *before, t, cx),
                        ChatItem::Assistant { at, parts, status, usage, live, meter, .. } => {
                            let all_text = assistant_text(parts);
                            let groups = tool_groups(parts);
                            let calls = assistant_tool_count(parts);
                            let mut col = div().debug_selector(move || format!("assistant-msg-{i}")).w_full().min_w_0().flex().flex_col().gap(px(8.))
                                .child(turn_head(title.clone(), at, calls, turn_duration(parts, *live, chat.turn_started_ms, now), t));
                            if let Some(thought) = thought_line(parts, *live, chat.turn_started_ms, now, t) {
                                col = col.child(thought);
                            }
                            let mut jobs: std::collections::BTreeMap<usize, Vec<usize>> = std::collections::BTreeMap::new();
                            for (k, part) in parts.iter().enumerate() {
                                if let AssistantPart::Tool(tool) = part {
                                    if is_job_row(tool) {
                                        let call = (0..k).rev().find(|j| matches!(parts.get(*j), Some(AssistantPart::Tool(t)) if !is_job_row(t) && !is_open_row(t)));
                                        if let Some(call) = call {
                                            jobs.entry(call).or_default().push(k);
                                        }
                                    }
                                }
                            }
                            let anchors = crate::trace::anchors(parts, &groups);
                            let opened = chat.expanded_earlier_steps.contains(&i);
                            let folded = crate::trace::fold(*live, anchors.len(), crate::trace::any_failed(parts), opened);
                            let hidden: std::collections::BTreeSet<usize> = anchors.iter().take(folded.hide).copied().collect();
                            let mut trace: Vec<AnyElement> = Vec::new();
                            let mut fold_row_pushed = false;
                            let mut seen_opened: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
                            let mut part_i = 0usize;
                            while part_i < parts.len() {
                                if !fold_row_pushed && anchors.first() == Some(&part_i) {
                                    fold_row_pushed = true;
                                    if let Some(row) = folded.row {
                                        trace.push(fold_row(project, i, row.steps, row.settled, opened, t, cx));
                                    }
                                }
                                if let Some((group_i, group)) = groups.iter().enumerate().find(|(_, g)| g.first_part == part_i) {
                                    if hidden.contains(&part_i) {
                                        part_i = group.end_part;
                                        continue;
                                    }
                                    let open = chat.expanded_tool_groups.contains(&(i, group_i));
                                    trace.extend(tool_group_row(project, i, group_i, group, parts, open, now, app, chat.selected_block, t, cx));
                                    part_i = group.end_part;
                                    continue;
                                }
                                match &parts[part_i] {
                                    AssistantPart::Text(text) => {
                                        col = flush_trace(col, &mut trace, t);
                                        let body = if text.trim().is_empty() {
                                            wrap_label(strings::t("chat.working"), px_size(14.), t.text).into_any_element()
                                        } else if let Some(key) = crate::ui::live::file_key(&kept.blocks, i, part_i, text) {
                                            let base = doc.borrow().first_block(i, part_i).unwrap_or(0);
                                            let mut cursor = crate::ui::selection::BlockCursor { ui: app.selection.clone(), next: base };
                                            copyable(app, &weak, Block::Assistant(i), Some(&all_text), chat.selected_block, CopyPlace::Aside, |badge| {
                                                let inner = crate::ui::live::block(&drawing, &key, text, 14., 21., &mut Some(&mut cursor), t, cx);
                                                match badge {
                                                    Some(aside) => div().relative().w_full().min_w_0().child(inner).children(Some(aside)).into_any_element(),
                                                    None => inner.into_any_element(),
                                                }
                                            })
                                        } else {
                                            let blocks = chat.markdown.borrow_mut().blocks(text);
                                            let base = doc.borrow().first_block(i, part_i).unwrap_or(0);
                                            copyable(app, &weak, Block::Assistant(i), Some(&all_text), chat.selected_block, CopyPlace::Aside, |badge| {
                                                div().min_w_0().mr(px(crate::ui::markdown::COPY_ROOM)).flex().flex_col().gap(px(8.)).children(crate::ui::markdown::render_selected(&blocks, 14., t.text, Some(crate::ui::markdown::PROSE_MEASURE), t, app, window, cx, &format!("md-{i}-{part_i}"), &app.selection, base, badge, Some(&drawing))).into_any_element()
                                            })
                                        };
                                        col = col.child(body);
                                    }
                                    AssistantPart::Thinking(_) => {}
                                    AssistantPart::Files(files) => {
                                        col = flush_trace(col, &mut trace, t);
                                        col = col.child(super::attachments::files_block(&sent_pictures, &pictures_key, project, files, t, cx));
                                    }
                                    AssistantPart::Tool(tool) => {
                                        if is_job_row(tool) {
                                            part_i += 1;
                                            continue;
                                        }
                                        if hidden.contains(&part_i) {
                                            part_i += 1;
                                            continue;
                                        }
                                        let j = parts[..part_i].iter().filter(|p| matches!(p, AssistantPart::Tool(_))).count();
                                        if is_open_row(tool) {
                                            if let Some(opened) = call_opened_task(tool, &session_tasks) {
                                                let first = first_open_turn.get(&opened.id).copied();
                                                if first == Some(i) && seen_opened.insert(opened.id.clone()) {
                                                    trace.push(opened_row(project, &opened.id, &opened.title, t, cx));
                                                }
                                                part_i += 1;
                                                continue;
                                            }
                                        }
                                        trace.extend(tool_row(project, i, j, tool, now, app, chat.selected_block, t, cx));
                                        for job_part in jobs.get(&part_i).cloned().unwrap_or_default() {
                                            if let Some(AssistantPart::Tool(job)) = parts.get(job_part) {
                                                trace.push(job_row(job, now, t));
                                            }
                                        }
                                    }
                                }
                                part_i += 1;
                            }
                            col = flush_trace(col, &mut trace, t);
                            for (id, task_title) in foot.get(&i).cloned().unwrap_or_default() {
                                if seen_opened.insert(id.clone()) {
                                    col = col.child(opened_row(project, &id, &task_title, t, cx));
                                }
                            }
                            let turn_no = meter.as_deref().and_then(crate::state::meter_turn).unwrap_or_else(|| 1 + items[..i].iter().filter(|item| matches!(item, ChatItem::Assistant { .. })).count());
                            if let Some(summary) = crate::state::details_row(usage.as_ref(), status.as_deref(), meter.as_deref(), calls, turn_no, *live) {
                                let p2 = project.to_owned();
                                let expanded = chat.expanded_details.contains(&i);
                                let body = meter.as_ref().filter(|_| expanded).map(|line| {
                                    div().id(ElementId::Name(format!("usage-body-{}", i).into())).w_full().min_w_0().max_h(px(DETAIL_BODY_MAX)).overflow_y_scroll().child(wrap_mono(line.clone(), t.muted))
                                });
                                col = col.child(
                                    div().id(ElementId::Name(format!("usage-{}", i).into())).debug_selector(move || format!("usage-{i}")).w_full().min_w_0().flex().flex_col().gap_1().mt_1().cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleUsage(p2.clone(), i), cx)))
                                        .child(
                                            div().w_full().min_w_0().h(px(DETAIL_LINE_H)).flex().items_center()
                                                .child(muted(summary, t).w_full().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis()),
                                        )
                                        .children(body),
                                );
                            }
                            if status.as_deref() == Some("error") && last_assistant == Some(i) {
                                col = col.children(chat.turn_error.as_deref().map(|error| turn_error_row(project, i, error, chat.turn_full, t, cx)));
                            }
                            col.into_any_element()
                        }
                                }.into_any_element(),
                                };
                                measured_row(i, top, contents, heights.clone(), asked.clone())
                            }))
                    )
            ),
        )
        .child(
            canvas(
                {
                    let asked_for_frame = asked.clone();
                    move |_, window, _| {
                    let at = (-f32::from(app_scroll.offset().y)).max(0.);
                    if (at - built_at).abs() >= 1. {
                        asked_for_frame.set(asked_for_frame.get() + 1);
                        window.request_animation_frame();
                    }
                    }
                },
                |_, _, _, _| (),
            )
            .absolute()
            .size_0(),
        );
    for id in drawn {
        app.pictures.drawn(&pictures_key, &id, crate::pictures::BUBBLE_HEIGHT);
    }
    let pane_w = f32::from(app.chat_scroll.bounds().size.width);
    let past_column = GUTTER_RIGHT + (pane_w - GUTTER_LEFT - GUTTER_RIGHT - COLUMN_MAX).max(0.);
    let sync = crate::ui::live::Sync {
        project: project.to_owned(),
        session: chat.session_id.clone(),
        wanted: app.state.live.wanted.clone(),
        live: app.state.live.live.clone(),
        visible: app.state.live.visible(),
        slots: app.live_slots.clone(),
        frames: app.live_frames.clone(),
        scroll: app.chat_scroll.clone(),
        foot: std::rc::Rc::new(std::cell::Cell::new(0.)),
        pill: app.live_pill.clone(),
        native: app.live_native.clone(),
        pages: kept.pages.clone(),
        tx: app.tx.clone(),
        weak: cx.weak_entity(),
        ran: app.live_ran.clone(),
    };
    let pill_at = app.live_pill.clone();
    let body = div()
        .id("chat-body")
        .relative()
        .flex_1()
        .min_h_0()
        .children(anchored_top.map(|at| {
            let scroll = app.chat_scroll.clone();
            canvas(move |_, _, _| {
                let x = scroll.offset().x;
                scroll.set_offset(point(x, px(-at)));
            }, |_, _, _, _| ()).absolute().size_0()
        }))
        .child(list)
        .children(unseen.then(|| {
            div()
                .id("chat-new-messages")
                .debug_selector(|| "chat-new-messages".to_owned())
                .absolute()
                .bottom(px(14.))
                .right(px(past_column))
                .px_3()
                .py_1()
                .rounded_full()
                .border_1()
                .border_color(t.accent)
                .bg(t.panel)
                .text_color(t.accent)
                .text_size(px(13.))
                .cursor_pointer()
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    let _ = this.chat_follow.jump_to_bottom();
                    this.chat_scroll.scroll_to_bottom();
                    cx.notify();
                }))
                .child(label(strings::t("chat.new_messages"), px_size(13.), t.accent))
                .child(canvas(move |bounds, _, _| pill_at.set(Some(f32::from(bounds.top()))), |_, _, _, _| ()).absolute().inset_0())
        }));
    div()
        .id("chat-scroll")
        .key_context("Chat")
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .on_action(cx.listener(|this, _: &ChatPrevious, _, cx| jump_to_person_message(this, MessageJump::Previous, cx)))
        .on_action(cx.listener(|this, _: &ChatNext, _, cx| jump_to_person_message(this, MessageJump::Next, cx)))
        .child(body)
        .children((composer::chat_mode(chat) == ChatMode::Conversation).then(|| compose(app, project, chat, t, window, cx)))
        .child(canvas(move |_, window, cx| sync.frame(window, cx), |_, _, _, _| ()).absolute().size_0())
        .into_any_element()
}

fn jump_to_person_message(app: &mut Shell, jump: MessageJump, cx: &mut Context<Shell>) {
    let project = app.selected_id();
    let chat = app.state.chat(&project);
    if app.chat_for.as_ref() != Some(&(project.clone(), chat.session_id.clone())) {
        return;
    }
    let scroll_top = (-f32::from(app.chat_scroll.offset().y)).max(0.);
    let Some(anchor) = Anchor::capture(&app.chat_laid, scroll_top, false) else { return };
    let Some(target) = person_message(&chat.items, anchor.row, jump) else { return };
    app.chat_follow.following = false;
    app.chat_jump = Some(Anchor { row: target, into: 0. });
    cx.notify();
}

fn measured_row(i: usize, top: f32, contents: AnyElement, heights: std::rc::Rc<std::cell::RefCell<crate::viewport::Heights>>, asked: std::rc::Rc<std::cell::Cell<u64>>) -> AnyElement {
    div()
        .debug_selector(move || format!("chat-row-{i}"))
        .absolute()
        .top(px(top))
        .left_0()
        .right_0()
        .min_w_0()
        .child(contents)
        .child(
            canvas(
                move |bounds, window, _| {
                    let changed = heights.borrow_mut().set(i, f32::from(bounds.size.height));
                    if changed {
                        asked.set(asked.get() + 1);
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| (),
            )
            .absolute()
            .inset_0(),
        )
        .into_any_element()
}

fn reminder_row(i: usize, at: &str, text: &str, source: &crate::model::WakeSource, t: &Theme) -> AnyElement {
    let subject = if source.subscription.trim().is_empty() {
        strings::tf("bot.wake.round", &[("kind", &source.kind), ("condition", &source.condition)])
    } else {
        strings::tf("chat.reminder.subject", &[("kind", &source.kind), ("subscription", &source.subscription), ("condition", &source.condition)])
    };
    let mut head = div().flex().flex_wrap().items_center().gap_2()
        .child(label(strings::t("chat.reminder"), px(12.), t.accent))
        .child(label(subject, px(12.), t.muted))
        .child(label(strings::clock(at), px(12.), t.muted).opacity(0.8))
        .child(label(strings::t("chat.reminder.not_instruction"), px(11.), t.muted).opacity(0.75));
    if source.coalesced > 1 {
        head = head.child(label(strings::tf("chat.reminder.coalesced", &[("n", &source.coalesced.to_string())]), px(11.), t.muted).opacity(0.75));
    }
    div().debug_selector(move || format!("reminder-{i}")).w_full().min_w_0().flex().flex_col().gap(px(6.)).px(px(12.)).py(px(9.)).rounded(px(10.)).bg(t.panel)
        .child(head)
        .children((!text.is_empty()).then(|| wrap_label(text.to_owned(), px_size(13.), t.muted)))
        .into_any_element()
}

fn older_row(text: String, project: &str, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let p = project.to_owned();
    div()
        .id("chat-older")
        .debug_selector(|| "chat-older".to_owned())
        .w_full()
        .min_w_0()
        .flex()
        .justify_center()
        .py(px(4.))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::LoadOlderChat(p.clone()), cx)))
        .child(muted(text, t))
        .into_any_element()
}

fn gap_row(i: usize, text: String, project: &str, before: i64, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let p = project.to_owned();
    div()
        .id(ElementId::Name(format!("chat-gap-{i}").into()))
        .debug_selector(move || format!("chat-gap-{i}"))
        .w_full()
        .min_w_0()
        .flex()
        .justify_center()
        .py(px(4.))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::LoadGap(p.clone(), before), cx)))
        .child(muted(text, t))
        .into_any_element()
}

fn system_notice(at: &str, text: &str, t: &Theme) -> Div {
    div().flex().justify_center().child(
        div().flex().items_center().gap_2().px_3().py(px(3.)).rounded_full().bg(t.panel).text_size(px(12.))
            .child(label(text.to_owned(), px_size(12.), t.muted))
            .child(label(strings::clock(at), px_size(12.), t.muted).opacity(0.8)),
    )
}

fn turn_error_row(project: &str, i: usize, error: &str, full: bool, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let title = if full { strings::t("chat.context_full") } else { strings::t("chat.failed") };
    div()
        .debug_selector(move || format!("turn-error-{i}"))
        .w_full()
        .min_w_0()
        .flex()
        .items_start()
        .gap_2()
        .px(px(10.))
        .py(px(8.))
        .rounded_md()
        .border_1()
        .border_color(t.tint(t.bad, 0.45))
        .bg(t.tint(t.bad, 0.12))
        .child(label("✗", px(13.), t.bad))
        .child(
            div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                .child(label(title, px_size(13.), t.bad).w_full().min_w_0().whitespace_normal())
                .children((!error.trim().is_empty()).then(|| label(error.to_owned(), px_size(12.), t.bad).w_full().min_w_0().whitespace_normal())),
        )
        .child(error_close(format!("turn-error-close-{i}"), format!("turn-error-close-{i}"), 18., project, t, cx))
        .into_any_element()
}

fn turn_head(title: SharedString, at: &str, calls: usize, duration_ms: Option<i64>, t: &Theme) -> Div {
    let mut row = div().flex().items_center().gap_2()
        .child(label(title, px(12.), t.text).font_weight(FontWeight::SEMIBOLD))
        .child(label(strings::clock(at), px(12.), t.muted));
    if calls > 0 {
        row = row.child(label("·", px(12.), t.muted));
        let text = match duration_ms {
            Some(ms) => strings::tf("chat.turn_calls", &[("n", &calls.to_string()), ("time", &strings::duration(ms as f64 / 1000.0))]),
            None => strings::tf("chat.turn_calls_only", &[("n", &calls.to_string())]),
        };
        row = row.child(label(text, px(12.), t.muted));
    }
    row
}

fn person_head(at: &str, steered: bool, delivery: Option<&Delivery>, t: &Theme) -> Div {
    div().flex().justify_end().child(
        div().flex().items_center().gap_2()
            .child(label(strings::t("chat.you"), px(12.), t.text))
            .child(label(strings::clock(at), px(12.), t.muted))
            .children(steered.then(|| label(strings::t("chat.steered"), px(12.), t.muted)))
            .children(matches!(delivery, Some(Delivery::Sending)).then(|| label(strings::t("chat.sending"), px(12.), t.warn))),
    )
}

fn unsent_row(project: &str, i: usize, text: &str, delivery: Option<&Delivery>, t: &Theme, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let Some(Delivery::NotSent(reason)) = delivery else { return None };
    let said = strings::tf("chat.not_sent", &[("reason", reason)]);
    let words_again = text.to_owned();
    let words_drop = text.to_owned();
    let p_again = project.to_owned();
    let p_drop = project.to_owned();
    let again = format!("unsent-again-{i}");
    let drop = format!("unsent-drop-{i}");
    Some(
        div().debug_selector(move || format!("unsent-{i}")).w_full().min_w_0().flex().items_start().gap_2()
            .child(label(said, px_size(12.), t.bad).flex_1().min_w_0().whitespace_normal().text_right())
            .child(div().id(ElementId::Name(again.clone().into())).debug_selector(move || again.clone()).flex_shrink_0().cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::SendAgain(p_again.clone(), i, words_again.clone()), cx)))
                .child(button(strings::t("chat.send_again"), t).text_size(px(12.))))
            .child(div().id(ElementId::Name(drop.clone().into())).debug_selector(move || drop.clone()).flex_shrink_0().flex().items_center().justify_center().size(px(18.)).rounded_sm().cursor_pointer()
                .hover(|s| s.bg(t.tint(t.bad, 0.18)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::UnsentDrop(p_drop.clone(), i, words_drop.clone()), cx)))
                .child(label(strings::t("chat.queue.delete"), px(12.), t.bad)))
            .into_any_element()
    )
}

fn turn_duration(parts: &[AssistantPart], live: bool, turn_started_ms: Option<i64>, now: i64) -> Option<i64> {
    if live {
        return turn_started_ms.map(|s| (now - s).max(0)).filter(|d| *d > 0);
    }
    let mut start: Option<i64> = None;
    let mut end = 0i64;
    for tool in assistant_tools(parts) {
        if tool.started_ms > 0 {
            start = Some(start.map_or(tool.started_ms, |s| s.min(tool.started_ms)));
        }
        if let Some(e) = tool.ended_ms.filter(|e| *e > 0) {
            end = end.max(e);
        }
    }
    start.filter(|s| end >= *s && end > 0).map(|s| end - s)
}

fn thought_line(parts: &[AssistantPart], live: bool, turn_started_ms: Option<i64>, now: i64, t: &Theme) -> Option<AnyElement> {
    let has = parts.iter().any(|p| matches!(p, AssistantPart::Thinking(text) if !text.trim().is_empty()));
    if !has {
        return None;
    }
    let ms = if live { turn_started_ms.map(|s| (now - s).max(0)).unwrap_or(0) } else { 0 };
    let words = strings::tf("chat.thought_for", &[("time", &strings::duration(ms as f64 / 1000.0))]);
    Some(label(words, px(12.), t.muted).into_any_element())
}

fn trace_block(rows: Vec<AnyElement>, t: &Theme) -> Div {
    div().relative().w_full().min_w_0().flex().flex_col().gap(px(8.))
        .children(rows)
        .child(div().absolute().left(px(6.)).top(px(4.)).bottom(px(4.)).w(px(1.)).bg(t.line))
}

fn flush_trace(col: Div, trace: &mut Vec<AnyElement>, t: &Theme) -> Div {
    if trace.is_empty() {
        return col;
    }
    let rows = std::mem::take(trace);
    col.child(trace_block(rows, t))
}

fn trace_row(mark: &str, mark_colour: Hsla, verb: &str, object: String, badge: Option<(String, Hsla)>, duration: String, chevron: Option<&str>, mono: bool, t: &Theme) -> Div {
    let object = label(object, px(12.), t.text);
    let object = if mono { object.font_family("Menlo") } else { object };
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_h(px(20.))
        .rounded(px(6.))
        .pl(px(20.))
        .pr(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(t.panel))
        .child(div().w(px(12.)).flex_shrink_0().child(label(mark.to_owned(), px(12.), mark_colour)))
        .child(div().w(px(44.)).flex_shrink_0().child(label(verb.to_owned(), px(12.), t.muted)))
        .child(div().flex_1().min_w_0().child(object.whitespace_nowrap().overflow_hidden().text_ellipsis()));
    if let Some((words, colour)) = badge {
        row = row.child(label(words, px(12.), colour).flex_shrink_0());
    }
    row = row
        .child(div().w(px(44.)).flex_shrink_0().flex().justify_end().child(label(duration, px(12.), t.muted).font_family("Menlo").whitespace_nowrap()))
        .child(div().w(px(16.)).flex_shrink_0().flex().justify_end().child(label(chevron.unwrap_or("").to_owned(), px(12.), t.muted)));
    row
}

fn child_row(text: String, duration: String, colour: Hsla, t: &Theme) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .pl(px(64.))
        .pr(px(6.))
        .min_h(px(20.))
        .rounded(px(6.))
        .hover(|s| s.bg(t.panel))
        .child(div().w(px(12.)).flex_shrink_0().child(label("·", px(12.), t.muted)))
        .child(div().flex_1().min_w_0().child(label(text, px(12.), colour).font_family("Menlo").whitespace_normal()))
        .child(div().w(px(44.)).flex_shrink_0().flex().justify_end().child(label(duration, px(12.), t.muted).font_family("Menlo").whitespace_nowrap()))
        .child(div().w(px(16.)).flex_shrink_0())
}

fn tool_group_row(project: &str, i: usize, group_i: usize, group: &ToolGroup, parts: &[AssistantPart], open: bool, _now: i64, app: &Shell, selected: Option<Block>, t: &Theme, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let p = project.to_owned();
    let failed = group.failed > 0;
    let mark = if failed { "✗" } else { "✓" };
    let mark_colour = if failed { t.bad } else { t.muted };
    let (lead, object) = group.words();
    let duration = strings::duration(group.elapsed_ms() as f64 / 1000.0);
    let badge = failed.then(|| (strings::t("chat.tool.failed_word").to_owned(), t.bad));
    let probe = format!("tool-group-{i}-{group_i}");
    let mut block = div()
        .id(ElementId::Name(format!("tool-group-{}-{}", i, group_i).into()))
        .debug_selector(move || probe.clone())
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            trace_row(mark, mark_colour, &lead, object, badge, duration, Some(if open { "▾" } else { "▸" }), true, t)
                .id(ElementId::Name(format!("tool-group-click-{}-{}", i, group_i).into()))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleToolGroup(p.clone(), i, group_i), cx))),
        );
    let objects = group.objects_line();
    if !objects.is_empty() {
        block = block.child(
            div().flex().w_full().min_w_0().pl(px(64.)).pr(px(6.)).child(
                label(objects, px(12.), t.muted).flex_1().min_w_0().font_family("Menlo").whitespace_nowrap().overflow_hidden().text_ellipsis(),
            ),
        );
    }
    if open {
        for (part, tool_ord) in group_rows(parts, group) {
            if let Some(AssistantPart::Tool(tool)) = parts.get(part) {
                block = block.child(child_tool_row(project, i, tool_ord, tool, t, app, selected, cx));
            }
        }
    }
    vec![block.into_any_element()]
}

fn child_tool_row(project: &str, i: usize, j: usize, tool: &ToolRow, t: &Theme, app: &Shell, selected: Option<Block>, cx: &mut Context<Shell>) -> AnyElement {
    let p = project.to_owned();
    let (mark, colour) = match tool.phase() {
        ToolPhase::Running => ("●", t.accent),
        ToolPhase::Done => ("✓", t.muted),
        ToolPhase::Failed => ("✗", t.bad),
        ToolPhase::Pending => ("○", t.muted),
    };
    let duration = tool.elapsed_text(now_ms());
    let mut block = div().id(ElementId::Name(format!("tool-child-{}-{}", i, j).into())).w_full().min_w_0().flex().flex_col().gap(px(4.))
        .child(
            div().id(ElementId::Name(format!("tool-child-click-{}-{}", i, j).into())).flex().items_center().gap(px(8.)).pl(px(64.)).pr(px(6.)).min_h(px(20.)).rounded(px(6.)).cursor_pointer().hover(|s| s.bg(t.panel))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleTool(p.clone(), i, j), cx)))
                .child(div().w(px(12.)).flex_shrink_0().child(label(mark, px(12.), colour)))
                .child(div().flex_1().min_w_0().child(label(row_object(tool), px(12.), t.text).when(tool.headline.is_none(), |l| l.font_family("Menlo")).whitespace_nowrap().overflow_hidden().text_ellipsis()))
                .child(div().w(px(44.)).flex_shrink_0().flex().justify_end().child(label(duration, px(12.), t.muted).font_family("Menlo")))
                .child(div().w(px(16.)).flex_shrink_0()),
        )
        .children(tool_body_lines(i, j, tool, t, app, selected, cx));
    let _ = &mut block;
    block.into_any_element()
}

fn tool_row(project: &str, i: usize, j: usize, tool: &ToolRow, now: i64, app: &Shell, selected: Option<Block>, t: &Theme, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let p2 = project.to_owned();
    let running = !tool.ended();
    let (mark, mark_colour) = match tool.phase() {
        ToolPhase::Running => ("●", t.accent),
        ToolPhase::Done => ("✓", t.muted),
        ToolPhase::Failed => ("✗", t.bad),
        ToolPhase::Pending => ("○", t.muted),
    };
    let species = crate::toolrow::Species::of(&tool.name);
    let lead = crate::toolrow::row_verb(tool);
    let object = row_object(tool);
    let duration = tool.elapsed_text(now);
    let badge = tool.failed.then(|| (strings::t("chat.tool.failed_word").to_owned(), t.bad));
    let chevron = (!running).then_some(if tool.expanded { "▾" } else { "▸" });
    let probe = format!("tool-{i}-{j}");
    let click_probe = format!("tool-click-{i}-{j}");
    let mut block = div()
        .id(ElementId::Name(format!("tool-{}-{}", i, j).into()))
        .debug_selector(move || probe.clone())
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            trace_row(mark, mark_colour, &lead, object, badge, duration, chevron, tool.headline.is_none(), t)
                .id(ElementId::Name(format!("tool-click-{}-{}", i, j).into()))
                .debug_selector(move || click_probe.clone())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleTool(p2.clone(), i, j), cx))),
        )
        .children(tool_body_lines(i, j, tool, t, app, selected, cx));
    let _ = &mut block;
    vec![block.into_any_element()]
}

fn tool_body_lines(i: usize, j: usize, tool: &ToolRow, t: &Theme, app: &Shell, selected: Option<Block>, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let weak = cx.weak_entity();
    let mut out = Vec::new();
    if tool.expanded {
        out.push(child_row(strings::t("chat.tool.arg").to_owned(), String::new(), t.muted, t).into_any_element());
        out.push(
            div().pl(px(64.)).pr(px(6.)).child(
                copyable(app, &weak, Block::Tool { msg: i, tool: j, part: ToolPart::Argument }, Some(&tool.arg), selected, CopyPlace::Inside, |_| wrap_mono(tool.arg.clone(), t.text).into_any_element()),
            ).into_any_element(),
        );
        if tool.shows_result() {
            out.push(child_row(strings::t("chat.tool.result").to_owned(), String::new(), t.muted, t).into_any_element());
            if let Some(result) = &tool.result {
                out.push(
                    div().pl(px(64.)).pr(px(6.)).child(
                        copyable(app, &weak, Block::Tool { msg: i, tool: j, part: ToolPart::Result }, Some(result), selected, CopyPlace::Inside, |_| wrap_mono(result.clone(), t.muted).into_any_element()),
                    ).into_any_element(),
                );
            }
        }
    }
    out
}

fn call_opened_task(tool: &ToolRow, tasks: &[crate::model::Task]) -> Option<OpenedTask> {
    if let Some(opened) = opened_task(tool) {
        return Some(opened);
    }
    if !is_open_row(tool) {
        return None;
    }
    let text = format!("{} {}", tool.arg, tool.result.as_deref().unwrap_or(""));
    tasks.iter().find(|task| text.contains(&task.id)).map(|task| OpenedTask { id: task.id.clone(), title: task.title.clone() })
}

fn job_row(tool: &ToolRow, now: i64, t: &Theme) -> AnyElement {
    let exit = crate::toolrow::job_exit(tool.result.as_deref().unwrap_or(""));
    let object = match exit {
        Some(code) if code != 0 => strings::tf("chat.tool.job_exit", &[("name", &tool.name), ("code", &code.to_string())]),
        _ => tool.name.clone(),
    };
    let colour = if tool.failed { t.bad } else { t.muted };
    let duration = tool.elapsed_text(now);
    child_row(object, duration, colour, t).into_any_element()
}

fn opened_row(project: &str, id: &str, title: &str, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let p = project.to_owned();
    let task = id.to_owned();
    let object = if title.is_empty() { id.to_owned() } else { strings::tf("chat.tool.opened_row", &[("id", id), ("title", title)]) };
    div()
        .id(ElementId::Name(format!("opened-{id}").into()))
        .w_full()
        .min_w_0()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::OpenTab(p.clone(), CentreTab::Task(task.clone())), cx)))
        .child(
            div().flex().items_center().gap(px(8.)).min_h(px(20.)).rounded(px(6.)).pl(px(20.)).pr(px(6.)).hover(|s| s.bg(t.panel))
                .child(div().w(px(12.)).flex_shrink_0().child(label("✓", px(12.), t.muted)))
                .child(div().w(px(44.)).flex_shrink_0().child(label(strings::t("tool.verb.open"), px(12.), t.muted)))
                .child(div().flex_1().min_w_0().child(label(object, px(12.), t.text).font_family("Menlo").whitespace_nowrap().overflow_hidden().text_ellipsis()))
                .child(div().w(px(44.)).flex_shrink_0())
                .child(div().w(px(16.)).flex_shrink_0().flex().justify_end().child(label("↗", px(12.), t.muted))),
        )
        .into_any_element()
}

fn fold_row(project: &str, i: usize, n: usize, settled: bool, open: bool, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let p = project.to_owned();
    let words = if settled {
        strings::tf("chat.tool.steps_folded", &[("n", &n.to_string())])
    } else {
        strings::tf("chat.tool.earlier", &[("n", &n.to_string())])
    };
    div()
        .id(ElementId::Name(format!("trace-fold-{i}").into()))
        .w_full()
        .min_w_0()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleEarlierSteps(p.clone(), i), cx)))
        .child(
            div().flex().items_center().gap(px(8.)).min_h(px(20.)).rounded(px(6.)).pl(px(20.)).pr(px(6.)).hover(|s| s.bg(t.panel))
                .child(div().w(px(12.)).flex_shrink_0().child(label("·", px(12.), t.muted)))
                .child(div().w(px(44.)).flex_shrink_0())
                .child(div().flex_1().min_w_0().child(label(words, px(12.), t.muted).font_family("Menlo").whitespace_nowrap().overflow_hidden().text_ellipsis()))
                .child(div().w(px(44.)).flex_shrink_0())
                .child(div().w(px(16.)).flex_shrink_0().flex().justify_end().child(label(if open { "▾" } else { "▸" }, px(12.), t.muted))),
        )
        .into_any_element()
}

fn session_strip(app: &Shell, project: &str, chat: &ChatState, t: &Theme, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let sid = chat.session_id.as_deref()?;
    let tasks = app.state.tasks.get(project).cloned().unwrap_or_default();
    let open = tasklist::open_session_tasks(&tasks, sid, chat.tasks_created.as_deref());
    if open.is_empty() {
        return None;
    }
    let waiting = open.iter().filter(|task| task.outcome() == crate::model::Outcome::WaitingForYou).count();
    let tasks_word = strings::count("n.tasks", open.len() as u64, "task", "tasks");
    let summary = strings::tf("chat.strip_summary", &[("tasks", &tasks_word), ("waiting", &waiting.to_string())]);
    let folded = chat.strip_folded;
    let p = project.to_owned();
    let mut strip = div()
        .id("session-strip")
        .debug_selector(|| "session-strip".to_owned())
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(8.))
        .py(px(6.))
        .rounded_md()
        .bg(t.panel)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::ToggleSessionStrip(p.clone()), cx)))
        .child(
            div().flex().items_center().gap(px(8.))
                .child(label(summary, px(12.), t.muted).flex_1().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis())
                .child(label(if folded { "▸" } else { "▾" }, px(12.), t.muted)),
        );
    if !folded {
        for task in open {
            let p = project.to_owned();
            let id = task.id.clone();
            let state = task.resuming.map(|r| r.words()).unwrap_or_else(|| chip_word(task.outcome()).to_owned());
            let colour = match task.outcome() {
                crate::model::Outcome::WaitingForYou => t.violet,
                crate::model::Outcome::Working => t.warn,
                crate::model::Outcome::Queued => t.muted,
                crate::model::Outcome::Stopped => t.bad,
                crate::model::Outcome::Done => t.ok,
            };
            let line = strings::tf("chat.strip_row", &[("title", &task.title), ("state", &state)]);
            strip = strip.child(
                div().id(ElementId::Name(format!("strip-task-{}", task.id).into())).flex().items_center().gap(px(8.)).rounded(px(4.)).px(px(4.)).py(px(2.)).hover(|s| s.bg(t.bg))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.dispatch(Msg::OpenTab(p.clone(), CentreTab::Task(id.clone())), cx)
                    }))
                    .child(label(line, px(12.), colour).flex_1().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis()),
            );
        }
    }
    Some(strip.into_any_element())
}

fn chip_word(o: crate::model::Outcome) -> &'static str {
    match o {
        crate::model::Outcome::Done => strings::t("chip.done"),
        crate::model::Outcome::WaitingForYou => strings::t("chip.waiting"),
        crate::model::Outcome::Working => strings::t("chip.working"),
        crate::model::Outcome::Queued => strings::t("chip.queued"),
        crate::model::Outcome::Stopped => strings::t("chip.stopped"),
    }
}

fn wrap_mono(s: impl Into<SharedString>, color: Hsla) -> Div {
    let s: SharedString = s.into();
    div().min_w_0().whitespace_normal().font_family("Menlo").text_size(px(12.)).text_color(color).child(record::wrap(s.clone(), s))
}
