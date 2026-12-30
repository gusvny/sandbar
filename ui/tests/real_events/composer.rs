#[gpui::test]
fn the_composer_sends_on_enter_and_breaks_the_line_on_shift_enter(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "composer", W, H);
    h.click("sidebar-new-session");
    assert!(h.read(|s| s.state.chat("harbor").session_id.is_some()), "a session is open:\n{}", h.text_snapshot());
    assert!(h.has_text(strings::t("chat.hint.send")), "an idle composer's hint says Enter sends:\n{}", h.text_snapshot());

    h.click("chat-box");
    h.type_text("hello");
    h.keys("shift-enter");
    h.type_text("world");

    let field = h.texts().into_iter().find(|t| t.starts_with("hello")).unwrap_or_default();
    assert_eq!(field, "hello\nworld", "Shift+Enter put a newline in the field, it did not send:\n{}", h.text_snapshot());
    assert!(h.fake.sent_texts().is_empty(), "nothing went out before Enter");

    h.keys("enter");

    assert_eq!(h.fake.sent_texts(), vec!["hello\nworld".to_owned()], "Enter sent the one message, newline and all");
    let last = h.read(|s| s.state.chat("harbor").items.first().cloned());
    assert!(matches!(last, Some(sandbar_ui::state::ChatItem::User { ref text, .. }) if text == "hello\nworld"), "the user's bubble holds the same text");

    h.fake.set_steering("s-new", true);
    h.dispatch(Msg::TurnStarted("harbor".into()));
    assert!(h.has_text(strings::t("chat.placeholder_steer")) && h.has_text(strings::t("chat.hint.queue")), "the composer says Enter queues while the turn runs:\n{}", h.text_snapshot());
    h.click("chat-box");
    h.type_text("and this");
    h.keys("enter");
    assert_eq!(h.fake.sent_texts().len(), 2, "the message went to the running turn, which took it: {:?}", h.fake.sent_texts());
    assert!(h.read(|s| s.state.chat("harbor").queue.is_empty() && s.state.chat("harbor").queue_in_flight.is_none()), "nothing waits in the tray: the turn has the message, and the tray shows only what the session holds");
    assert!(h.read(|s| s.state.chat("harbor").items.iter().any(|i| matches!(i, sandbar_ui::state::ChatItem::User { text, steered: true, .. } if text == "and this"))), "it stands in the transcript as the person's steered message:\n{}", h.text_snapshot());
}

#[gpui::test]
fn the_composer_keeps_each_session_s_own_draft(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "composer-draft", W, H);
    let open = |h: &mut Harness| h.read(|s| s.state.chat("harbor").session_id.clone());

    h.click("sidebar-row-s-kelp");
    assert_eq!(open(&mut h), Some("s-kelp".to_owned()), "Kelp is open");
    h.click("chat-box");
    h.type_text("a note for kelp");
    assert!(h.has_text("a note for kelp"), "the composer holds what was typed:\n{}", h.text_snapshot());
    assert_eq!(h.read(|s| s.state.chat("harbor").draft.clone()), "a note for kelp", "the draft is the session's, before anything is sent");

    h.click("sidebar-row-s-manta");
    assert_eq!(open(&mut h), Some("s-manta".to_owned()), "Manta is open");
    assert!(!h.has_text("a note for kelp"), "the other session's composer is empty:\n{}", h.text_snapshot());
    assert_eq!(h.read(|s| s.state.chat("harbor").draft.clone()), "", "…and so is its draft");

    h.click("chat-box");
    h.type_text("a note for manta");
    h.keys("enter");
    assert_eq!(h.fake.sent_texts(), vec!["a note for manta".to_owned()], "only the words typed for Manta went out");

    h.click("sidebar-row-s-kelp");
    assert_eq!(open(&mut h), Some("s-kelp".to_owned()), "back on Kelp");
    assert!(h.has_text("a note for kelp"), "Kelp's draft is back in the composer:\n{}", h.text_snapshot());
    assert_eq!(h.read(|s| s.state.chat("harbor").draft.clone()), "a note for kelp", "and it is Kelp's draft");
    h.click("chat-box");
    h.keys("enter");
    assert_eq!(h.fake.sent_texts(), vec!["a note for manta".to_owned(), "a note for kelp".to_owned()], "Enter sends it to Kelp");
}

#[gpui::test]
fn a_draft_given_at_start_shows_in_the_composer(cx: &mut TestAppContext) {
    let mut h = Harness::open_with(cx, "composer-draft-start", W, H, |a| {
        a.project = Some("harbor".into());
        a.session = Some("s-kelp".into());
        a.draft = Some("half a question".into());
    });
    assert!(h.has_text("half a question"), "the draft is in the composer:\n{}", h.text_snapshot());
    assert_eq!(h.read(|s| s.state.chat("harbor").draft.clone()), "half a question", "and it is the session's draft");
    assert!(h.fake.sent_texts().is_empty(), "nothing was sent");
}

#[gpui::test]
fn a_bot_s_session_and_a_person_s_do_not_share_the_composer(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "composer-bot", W, H);
    h.click("sidebar-row-s-kelp");
    h.click("chat-box");
    h.type_text("for the person's session");
    assert!(h.has_text("for the person's session"), "the person's draft is in the composer");

    h.dispatch(Msg::PickSession("harbor".into(), "s-nightwatch".into()));
    assert_eq!(h.read(|s| s.state.chat("harbor").session_id.clone()), Some("s-nightwatch".to_owned()), "the bot's session is open");
    assert!(!h.has_text("for the person's session"), "the bot's composer does not hold the person's draft:\n{}", h.text_snapshot());

    h.dispatch(Msg::PickSession("harbor".into(), "s-kelp".into()));
    assert!(h.has_text("for the person's session"), "and the person's draft is still theirs:\n{}", h.text_snapshot());
    assert_eq!(h.read(|s| s.state.chat("harbor").draft.clone()), "for the person's session");
}

fn newest_message_clears_the_composer(h: &mut Harness, where_: &str, msg: usize) -> Pixels {
    use sandbar_ui::ui::chat::BOTTOM_AIR;
    let composer = h.bounds("chat-composer");
    let newest = h.bounds(&format!("assistant-msg-{msg}"));
    let air = composer.top() - newest.bottom();
    assert!(air >= px(BOTTOM_AIR) - px(0.5), "{where_}: the newest message's bottom is above the composer's top, with the air between: {air:?} newest {newest:?} composer {composer:?}");
    air
}

#[gpui::test]
fn a_new_message_is_never_behind_the_composer(cx: &mut TestAppContext) {
    use sandbar_ui::ui::chat::{BOTTOM_AIR, bottom_padding};
    let mut h = open_fin(cx, "composer-clearance", 900., 700.);
    h.dispatch(Msg::RailResize(360.0, 900.0));
    let n = h.read(|s| s.state.chat("harbor").items.len());
    assert_eq!(n, 4, "the transcript holds the fixture's four messages");
    assert!(h.read(|s| s.chat_scroll.max_offset().height) > px(0.), "the transcript runs past the list: it has to scroll");
    assert!(h.read(|s| s.chat_scroll.offset().y) < px(0.), "it starts at its newest message");
    let composer = h.bounds("chat-composer");
    assert!(composer.size.height > px(40.), "the composer has a height of its own: {composer:?}");
    assert_eq!(bottom_padding(f32::from(composer.size.height)), BOTTOM_AIR, "the transcript's padding is the air: it ends above the band now, so the band's height is not added to it");
    let list = h.bounds("chat-list");
    assert!(list.bottom() <= composer.top() + px(0.5), "the scroll area ends where the band begins: list {list:?} composer {composer:?}");

    h.click("chat-box");
    h.type_text("and one more question");
    h.keys("enter");
    let sent = h.fake.sent_texts();
    assert_eq!(sent, vec!["and one more question".to_owned()], "Enter sent the message");
    let n2 = h.read(|s| s.state.chat("harbor").items.len());
    assert!(n2 >= n + 2, "the person's message and the reply came in: {n} -> {n2}");

    let composer = h.bounds("chat-composer");
    let bubble = h.bounds(&format!("user-bubble-{n}"));
    assert!(bubble.bottom() <= composer.top() - px(BOTTOM_AIR) + px(0.5), "the new bubble's bottom lies above the composer's top, with the air between: bubble {bubble:?} composer {composer:?}");
    newest_message_clears_the_composer(&mut h, "after the turn", n2 - 1);
    let column = h.bounds("chat-column");
    let list = h.read(|s| s.chat_scroll.bounds());
    assert!((list.bottom() - column.bottom() - px(BOTTOM_AIR)).abs() <= px(1.), "the transcript keeps the air as its bottom padding (the band is below it, not over it): list {list:?} column {column:?} composer {composer:?}");

    h.dispatch(Msg::TurnStarted("harbor".into()));
    let taller = h.bounds("chat-composer");
    assert!(taller.size.height > composer.size.height, "the status line made the composer taller: {composer:?} -> {taller:?}");
    let streaming = format!("assistant-msg-{}", n2);
    let reply = h.bounds(&streaming);
    assert!(reply.bottom() <= taller.top() - px(BOTTOM_AIR) + px(1.), "the running turn's block is above the composer: reply {reply:?} composer {taller:?}");
    let text: String = "Streaming now. ".repeat(40);
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text(text)));
    let streaming = format!("assistant-msg-{}", n2);
    let reply = h.bounds(&streaming);
    assert!(reply.size.height > px(100.), "the streamed text grew the block: {reply:?}");
    newest_message_clears_the_composer(&mut h, "while streaming", n2);
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "turns": 1, "usage": {"input": 10, "output": 5, "cached": 0}}))));
    newest_message_clears_the_composer(&mut h, "after the stream ended", n2);

    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "stopped", "turns": 1}))));
    let stopped = h.bounds("chat-composer");
    assert!(stopped.size.height >= composer.size.height + px(24.), "the stopped lines made the composer taller: {composer:?} -> {stopped:?}");
    newest_message_clears_the_composer(&mut h, "after a stop", n2 + 1);

    let png = include_bytes!("../../core/tests/fixtures/orca.png").to_vec();
    h.dispatch(Msg::PasteImage("harbor".into(), "pasted-1.png".into(), "image/png", png));
    let with_chip = h.bounds("chat-composer");
    assert!(with_chip.size.height > stopped.size.height, "the chip made the composer taller: {stopped:?} -> {with_chip:?}");
    assert!(h.read(|s| s.chat_follow.following), "still at the end, following");
    newest_message_clears_the_composer(&mut h, "after a paste", n2 + 1);

    h.resize(1200., 700.);
    h.draw();
    newest_message_clears_the_composer(&mut h, "after the window grew", n2 + 1);
    h.resize(1300., 700.);
    h.draw();
    newest_message_clears_the_composer(&mut h, "after the window grew further", n2 + 1);
    h.resize(1200., 700.);
    h.draw();
    newest_message_clears_the_composer(&mut h, "after the window shrank", n2 + 1);
    h.dispatch(Msg::RailResize(520.0, 1200.0));
    h.draw();
    newest_message_clears_the_composer(&mut h, "after the divider moved", n2 + 1);
    assert!(h.read(|s| s.chat_follow.following), "still at the end, following");

    let pane = h.bounds("chat-pane");
    h.wheel_up(point(pane.right() - px(12.), pane.top() + px(100.)), 3, 10.0);
    assert!(!h.read(|s| s.chat_follow.following), "the reader left the bottom");
    let offset = h.read(|s| s.chat_scroll.offset().y);
    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("A reply that arrives while the reader is away. ".repeat(4))));
    assert!(!h.read(|s| s.chat_follow.following) && h.read(|s| s.chat_follow.unseen), "new content while the reader is away is unseen, not followed");
    let after = h.read(|s| s.chat_scroll.offset().y);
    assert!((after - offset).abs() <= px(1.), "the list stayed where the reader put it: {offset:?} -> {after:?}");
    let pill = h.bounds("chat-new-messages");
    let composer = h.bounds("chat-composer");
    assert!(pill.bottom() <= composer.top(), "the pill sits above the composer: {pill:?} composer {composer:?}");
    h.click("chat-new-messages");
    assert!(h.read(|s| s.chat_follow.following) && !h.read(|s| s.chat_follow.unseen), "the pill brought the reader back to the end");
    newest_message_clears_the_composer(&mut h, "after the pill", n2 + 2);
}

#[gpui::test]
fn the_copy_control_is_to_the_right_of_the_text_and_never_over_it(cx: &mut TestAppContext) {
    for (w, hgt, name) in [(1440., 900., "copy-1440"), (2433., 1723., "copy-2433")] {
        let mut h = open_fin(cx, name, w, hgt);
        let where_ = if w < 2000. { "at 1440 × 900" } else { "at 2433 × 1723" };
        let pane = h.bounds("chat-pane");
        let column = h.bounds("chat-column");
        let prose = h.text_bounds(sandbar_ui_core::fixtures::FIN_PARAGRAPH).unwrap_or_else(|| panic!("{where_}: the paragraph is drawn:\n{}", h.text_snapshot()));
        let copy = h.bounds("copy-Assistant(1)");
        assert!(copy.left() >= prose.right(), "{where_}: the control is to the right of the text: copy {copy:?} prose {prose:?}");
        assert!(copy.left() - prose.right() <= px(8.), "{where_}: …just past its edge: copy {copy:?} prose {prose:?}");
        assert!((copy.top() - prose.top()).abs() <= px(1.), "{where_}: …at the block's top: copy {copy:?} prose {prose:?}");
        assert!(copy.right() <= pane.right(), "{where_}: …and inside the pane: copy {copy:?} pane {pane:?}");
        if w > 2000. {
            assert!(copy.right() <= column.right(), "{where_}: inside the wide column: copy {copy:?} column {column:?}");
        }
        assert_no_text_under(&mut h, copy, &format!("{where_}, the reply's control"));

        let text = h.text_bounds(sandbar_ui_core::fixtures::FIN_USER).unwrap_or_else(|| panic!("{where_}: the long user message is drawn:\n{}", h.text_snapshot()));
        let bubble = h.bounds("user-bubble-0");
        let copy = h.bounds("copy-User(0)");
        assert!(copy.left() >= bubble.right(), "{where_}: the control is to the right of the bubble: copy {copy:?} bubble {bubble:?}");
        assert!((copy.top() - bubble.top()).abs() <= px(1.), "{where_}: …at the bubble's top: copy {copy:?} bubble {bubble:?}");
        assert!(!copy.intersects(&text), "{where_}: …never over its text: copy {copy:?} text {text:?}");
        assert_no_text_under(&mut h, copy, &format!("{where_}, the user message's control"));

        let copy = h.bounds("copy-Assistant(3)");
        assert_no_text_under(&mut h, copy, &format!("{where_}, the last reply's control"));

        let pane = h.bounds("chat-pane");
        let composer = h.bounds("chat-composer");
        h.wheel_up(point(pane.center().x, pane.top() + px(100.)), 60, 10.0);
        let copy = h.bounds("copy-Assistant(1)");
        assert!(copy.top() >= pane.top() && copy.bottom() <= composer.top(), "{where_}: the wheel brought the reply's control into view: {copy:?} pane {pane:?} composer {composer:?}");
        h.mouse_move(copy.center());
        assert_eq!(h.read(|s| s.hover_block), Some(sandbar_ui::copy::Block::Assistant(1)), "{where_}: the mouse over the control hovers the reply");
        h.click_at(copy.center());
        let copied = h.clipboard_text().unwrap_or_default();
        assert!(copied.contains(sandbar_ui_core::fixtures::FIN_PARAGRAPH) && copied.contains(sandbar_ui_core::fixtures::FIN_TABLE_HEAD), "{where_}: the click copied the reply: {copied:?}");
        assert!(h.has_text("Copied"), "{where_}: the control says so:\n{}", h.text_snapshot());
    }
}

#[gpui::test]
fn the_copy_flash_lives_on_the_harness_clock_not_the_host_s(cx: &mut TestAppContext) {
    use sandbar_ui::ui::chat::FLASH_MS;
    let mut h = open_orca(cx, "copy-clock", W, H);
    let opened_at = sandbar_ui::state::now_ms();
    h.click("table-copy-md-1-0-2");
    assert!(h.has_text("Copied"), "the control says so right after the click:\n{}", h.text_snapshot());
    assert_eq!(sandbar_ui::state::now_ms(), opened_at, "the app's clock stood still while the click and its frames ran");
    for _ in 0..3 {
        h.pump();
    }
    assert!(h.has_text("Copied"), "…and it still does after more frames: the label's lifetime is not the host's wall clock:\n{}", h.text_snapshot());
    h.advance(FLASH_MS as u64 - 1);
    assert!(h.has_text("Copied"), "…until the harness's clock is one millisecond short of the flash's end:\n{}", h.text_snapshot());
    h.advance(1);
    assert!(!h.has_text("Copied") && h.has_text("Copy as Markdown"), "…and not one millisecond past it:\n{}", h.text_snapshot());
    assert_eq!(sandbar_ui::state::now_ms(), opened_at + FLASH_MS, "the time the harness advanced is the time the app sees");
}

#[gpui::test]
fn the_chat_column_is_left_aligned_after_the_sidebar_at_both_window_sizes(cx: &mut TestAppContext) {
    use sandbar_ui::ui::chat::{COLUMN_MAX, GUTTER_LEFT};
    for (w, hgt, name) in [(2433., 1723., "column-2433"), (1440., 900., "column-1440")] {
        let mut h = open_fin(cx, name, w, hgt);
        let where_ = if w > 2000. { "at 2433 × 1723" } else { "at 1440 × 900" };
        let sidebar = h.bounds("session-sidebar");
        let pane = h.bounds("chat-pane");
        let column = h.bounds("chat-column");
        assert!((pane.left() - sidebar.right()).abs() <= px(0.5), "{where_}: the pane starts where the sidebar ends: pane {pane:?} sidebar {sidebar:?}");
        let text = h.text_bounds(sandbar_ui_core::fixtures::FIN_PARAGRAPH).unwrap_or_else(|| panic!("{where_}: the paragraph is drawn:\n{}", h.text_snapshot()));
        assert!((text.left() - (sidebar.right() + px(GUTTER_LEFT))).abs() <= px(0.5), "{where_}: the text's left edge is the sidebar plus 32 px: text {text:?} sidebar {sidebar:?}");
        let last = h.text_bounds("The transcript follows the pane now").unwrap_or_else(|| panic!("{where_}: the last reply is drawn:\n{}", h.text_snapshot()));
        assert!((last.left() - text.left()).abs() <= px(0.5), "{where_}: every paragraph starts at the same left edge: last {last:?} first {text:?}");

        let painted = h.painted();
        let para = painted.iter().find(|p| p.text.contains(sandbar_ui_core::fixtures::FIN_PARAGRAPH)).unwrap();
        let hundred: String = para.text.chars().take(100).collect();
        let hundred = h.text_width(&hundred, 14.);
        assert!(para.bounds.size.width <= hundred + px(0.5), "{where_}: the measure is under 100 characters: {} vs {hundred:?}", f32::from(para.bounds.size.width));
        for (what, id) in [("the code block", "code-md-1-3-1"), ("the table", "table-md-1-3-2"), ("the tool group", "tool-group-1-0"), ("the reply", "assistant-msg-1")] {
            let b = h.bounds(id);
            assert!((b.left() - column.left()).abs() <= px(1.) && (b.right() - column.right()).abs() <= px(1.), "{where_}: {what} spans the column: {b:?} column {column:?}");
        }
        let width = f32::from(column.size.width);
        assert!(width <= COLUMN_MAX + 0.5, "{where_}: the column is at most 1400 px: {width}");
        if w > 2000. {
            assert!((width - COLUMN_MAX).abs() <= 0.5, "{where_}: …and reaches 1400 px on a wide pane: {width}");
        } else {
            assert!((width - (f32::from(pane.size.width) - GUTTER_LEFT - sandbar_ui::ui::chat::GUTTER_RIGHT)).abs() <= 0.5, "{where_}: …and is the pane minus its gutters on a narrow one: {width} pane {pane:?}");
        }
        let list = h.read(|s| s.chat_scroll.bounds());
        let table = h.bounds("table-md-1-3-2");
        let in_list = |p: &sandbar_ui::ui::record::PaintedText| p.bounds.top() >= list.top() && p.bounds.bottom() <= list.bottom();
        for p in h.painted().iter().filter(|p| in_list(p) && p.bounds.right() > pane.left()) {
            assert!(p.bounds.left() >= column.left() - px(0.5), "{where_}: nothing is drawn left of the column: {:?} {:?}", p.text, p.bounds);
        }
        let past_table = |p: &sandbar_ui::ui::record::PaintedText| p.bounds.top() >= table.top() - px(1.) && p.bounds.bottom() <= table.bottom() + px(1.) && p.bounds.left() >= table.right() - px(1.);
        for p in h.painted().iter().filter(|p| in_list(p) && p.bounds.right() <= pane.right() + px(1.) && p.bounds.left() >= column.right() + px(sandbar_ui::ui::markdown::COPY_ROOM) && !past_table(p)) {
            panic!("{where_}: what remains on the right of the column is empty, but the frame drew {:?} at {:?}: column {column:?}", p.text, p.bounds);
        }
        let composer = h.bounds("chat-composer");
        let field = h.bounds("chat-box");
        let card = h.bounds("composer-card");
        let inset = f32::from(field.left() - column.left());
        assert!((card.left() - column.left()).abs() <= px(0.5) && inset > 0. && inset <= 12., "{where_}: the composer's card is flush with the column and its field sits just inside it: field {field:?} card {card:?} column {column:?}");
        assert!((composer.left() - pane.left()).abs() <= px(0.5) && (composer.right() - pane.right()).abs() <= px(0.5), "{where_}: the composer spans the pane: composer {composer:?} pane {pane:?}");
    }
}

#[gpui::test]
fn the_composer_is_its_own_surface_below_the_transcript(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "composer-surface", W, H);
    let band = h.bounds("chat-composer");
    let card = h.bounds("composer-card");
    let field = h.bounds("chat-box");
    let footer = h.bounds("composer-footer");
    let list = h.bounds("chat-list");
    let pane = h.bounds("chat-pane");
    assert!(card.is_contained_within(&band), "the input's card lies inside the band: card {card:?} band {band:?}");
    assert!(field.is_contained_within(&card) && footer.is_contained_within(&card), "the field and the footer are in the card: field {field:?} footer {footer:?} card {card:?}");
    assert!(list.bottom() <= band.top() + px(0.5), "the transcript's scroll area ends above the band: list {list:?} band {band:?}");
    assert!((band.bottom() - pane.bottom()).abs() <= px(0.5) && (band.size.width - pane.size.width).abs() <= px(0.5), "the band is the pane's foot, as wide as the pane: band {band:?} pane {pane:?}");
    let (bg, panel) = h.read(|s| (s.theme.bg, s.theme.panel));
    assert_ne!(bg, panel, "the band's surface and the transcript's background are different colours");
    assert!(card.top() > band.top(), "the card is inset in the band, under its hairline: card {card:?} band {band:?}");
}

#[gpui::test]
fn the_composer_footer_carries_the_role_model_permission_and_ctx(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "composer-footer", W, H);
    h.fake.set_session_context("s-orca", 46_000, 128_000);
    open_session(&mut h, "s-orca");
    let footer = h.bounds("composer-footer");
    let header = h.bounds("chat-header");
    let painted = h.painted();
    let in_footer = |text: &str| painted.iter().find(|p| p.text.trim() == text).map(|p| p.bounds);
    for word in ["developer", "deepseek-v4-flash", "Workspace write", "ctx 36% · 46k of 128k"] {
        let bounds = in_footer(word).unwrap_or_else(|| panic!("the footer says {word:?}:\n{}", h.text_snapshot()));
        assert!(bounds.is_contained_within(&footer) && !bounds.is_contained_within(&header), "{word:?} is in the composer's footer, not the header: bounds {bounds:?} footer {footer:?} header {header:?}");
    }
    assert!(h.has_text("Orca"), "the header keeps the session's name:\n{}", h.text_snapshot());

    let chip = h.bounds("model-menu");
    assert!(chip.is_contained_within(&footer), "the model's chip is in the footer: chip {chip:?} footer {footer:?}");
    h.click("model-menu");
    let popup = h.bounds("model-popup");
    assert!(popup.bottom() <= chip.top() + px(1.), "the model menu opens upward from its chip: popup {popup:?} chip {chip:?}");
    assert!(h.has_text("deepseek-v4-flash"), "the menu lists the model:\n{}", h.text_snapshot());
    h.click("model-menu");

    let chip = h.bounds("permission-menu");
    assert!(chip.is_contained_within(&footer), "the permission's chip is in the footer: chip {chip:?} footer {footer:?}");
    h.click("permission-menu");
    let popup = h.bounds("permission-popup");
    assert!(popup.bottom() <= chip.top() + px(1.), "the permission menu opens upward from its chip: popup {popup:?} chip {chip:?}");
    assert!(h.has_text("Read only") && h.has_text("Workspace write") && h.has_text("Full access"), "the menu lists the three permissions:\n{}", h.text_snapshot());
    h.click("permission-menu");

    let colour_of = |h: &mut Harness, words: &str| h.painted().into_iter().find(|p| p.text.trim() == words).and_then(|p| p.colour);
    let (muted, warn, bad) = h.read(|s| (s.theme.muted, s.theme.warn, s.theme.bad));
    assert_eq!(colour_of(&mut h, "ctx 36% · 46k of 128k"), Some(muted), "a calm share reads quietly");
    h.fake.set_session_context("s-orca", 96_000, 128_000);
    open_session(&mut h, "s-orca");
    assert_eq!(colour_of(&mut h, "ctx 75% · 96k of 128k"), Some(warn), "above 70% it is amber");
    h.fake.set_session_context("s-orca", 122_000, 128_000);
    open_session(&mut h, "s-orca");
    assert_eq!(colour_of(&mut h, "ctx 95% · 122k of 128k"), Some(bad), "above 90% it is red");
}

#[gpui::test]
fn the_model_menu_is_bounded_by_the_window_and_scrolls_to_every_model(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "composer-model-menu", W, H);
    let ids: Vec<String> = (1..=44).map(|i| format!("model-{i:02}")).collect();
    let all: Vec<&str> = ids.iter().map(String::as_str).collect();
    let first = all[0];
    let last = all[all.len() - 1];
    h.fake.set_session_models("s-orca", &all, Some(last));
    open_session(&mut h, "s-orca");

    h.click("model-menu");
    let chip = h.bounds("model-menu");
    let popup = h.bounds("model-popup");
    let list = h.bounds("model-popup-list");
    assert!(popup.top() >= px(0.) && popup.bottom() <= chip.top() + px(1.), "the popup opens upward from its chip and its top edge stays inside the window: popup {popup:?} chip {chip:?}");
    assert!(popup.size.height <= px(H) && list.size.height < popup.size.height, "the popup is bounded by the window and the list fills it: popup {popup:?} list {list:?}");
    assert!(text_in(&mut h, popup, last).is_some(), "the chosen model is in view when the popup opens:\n{}", h.text_snapshot());
    assert!(text_in(&mut h, popup, first).is_none(), "forty-four models do not fit, so the first one starts out of view:\n{}", h.text_snapshot());

    let mut reached = false;
    for _ in 0..40 {
        if text_in(&mut h, popup, first).is_some() {
            reached = true;
            break;
        }
        h.wheel_up(popup.center(), 2, 10.0);
    }
    assert!(reached, "the wheel scrolls the list up to its first model:\n{}", h.text_snapshot());
    assert!(text_in(&mut h, popup, last).is_none(), "the chosen model has scrolled out of view:\n{}", h.text_snapshot());
    let top = text_in(&mut h, popup, first).expect("the first model is on screen");
    h.click_at(top.center());
    assert_eq!(h.read(|s| s.state.chat("harbor").model.clone()), Some(first.to_owned()), "the first model of the list can be chosen");

    h.click("model-menu");
    let popup = h.bounds("model-popup");
    assert!(text_in(&mut h, popup, first).is_some(), "the newly chosen model is in view when the popup opens again:\n{}", h.text_snapshot());
    h.wheel_pixels(popup.center(), -600.);
    assert!(text_in(&mut h, popup, first).is_none(), "the trackpad scrolls the list as the wheel does:\n{}", h.text_snapshot());
    let mut reached = false;
    for _ in 0..40 {
        if text_in(&mut h, popup, last).is_some() {
            reached = true;
            break;
        }
        h.wheel(popup.center(), 2, 10.0);
    }
    assert!(reached, "the wheel scrolls the list down to its last model:\n{}", h.text_snapshot());
    let bottom = text_in(&mut h, popup, last).expect("the last model is on screen");
    h.click_at(bottom.center());
    assert_eq!(h.read(|s| s.state.chat("harbor").model.clone()), Some(last.to_owned()), "the last model of the list can be chosen");

    h.click("permission-menu");
    let chip = h.bounds("permission-menu");
    let popup = h.bounds("permission-popup");
    assert!(popup.bottom() <= chip.top() + px(1.) && popup.top() >= px(0.), "the permission menu still opens upward from its chip: popup {popup:?} chip {chip:?}");
    for word in ["Read only", "Workspace write", "Full access"] {
        assert!(text_in(&mut h, popup, word).is_some(), "a menu of three entries shows all three: {word:?}\n{}", h.text_snapshot());
    }
}
