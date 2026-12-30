#[gpui::test]
fn an_html_page_outside_the_live_window_is_not_built_and_goes_live_when_scrolled_in(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-window", W, H);
    let mut messages = vec![page_message(1, "page one")];
    for i in 1..=40 {
        messages.push(user_message(i + 1, &format!("Filler message {i}")));
    }
    open_manta(&mut h, messages);
    let key = "live-0-0-0";

    let list = h.bounds("chat-list");
    let rows = h.bounds("chat-rows");
    assert!(rows.size.height > list.size.height * 3., "the transcript runs for more than three screens: {rows:?} {list:?}");
    assert!(!h.has_text("Filler message 1"), "the oldest rows are more than a screen above the viewport: not built (no text, no card)");
    assert!(h.mark_bounds("live-card-live-0-0-0").is_none(), "so the page's card is not drawn");
    assert!(h.mark_bounds("live-live-0-0-0").is_none(), "and neither is the page");
    assert!(!h.has_text("<!-- page one -->"), "none of the page's text is built:\n{}", h.text_snapshot());
    assert!(!h.read(|s| s.state.live.is_live(key)), "the page is not live: {}", live_words(&mut h));
    assert!(h.read(|s| s.state.live.wanted.is_empty() && s.state.live.live.is_empty()), "nothing is in the live window: {}", live_words(&mut h));

    h.wheel_up(list.center(), 60, 10.0);
    let list = h.bounds("chat-list");
    let live = h.mark_bounds("live-live-0-0-0").unwrap_or_else(|| panic!("the page's place is drawn once it is in the live window:\n{}", h.text_snapshot()));
    assert!(live.top() >= list.top() - px(1.) && live.bottom() <= list.bottom() + px(1.), "…inside the chat's viewport: page {live:?} list {list:?}");
    assert!(h.read(|s| s.state.live.is_live(key) && s.state.live.visible() == vec![key.to_owned()]), "the reducer made it live: {}", live_words(&mut h));
    assert!(h.mark_bounds("live-card-live-0-0-0").is_none(), "the card is gone");

    h.wheel(list.center(), 60, 10.0);
    assert!(!h.read(|s| s.state.live.is_live(key)), "the page left the live window and was detached: {}", live_words(&mut h));
    assert!(h.read(|s| s.state.live.live.is_empty() && s.state.live.visible().is_empty()));
    assert!(!h.has_text("Filler message 1"), "the first rows left the built window again");
    assert!(h.mark_bounds("live-card-live-0-0-0").is_none(), "so no card is drawn");
}

#[gpui::test]
fn a_page_resting_at_the_live_window_s_edge_stays_its_card(cx: &mut TestAppContext) {
    use sandbar_ui::ui::live::HEADER;
    let mut h = Harness::open(cx, "live-edge", W, H);
    let mut messages = Vec::new();
    let mut id = 1;
    for i in 1..=25 {
        messages.push(user_message(id, &format!("Before {i}")));
        id += 1;
    }
    messages.push(page_message(id, "page one"));
    let key = format!("live-{}-0-0", 25);
    id += 1;
    for i in 1..=20 {
        messages.push(user_message(id, &format!("After {i}")));
        id += 1;
    }
    open_manta(&mut h, messages);
    let list = h.bounds("chat-list");
    assert!(h.read(|s| f32::from(s.chat_scroll.max_offset().height) > 3. * f32::from(list.size.height)), "a transcript that runs for more than three screens: {}", h.read(|s| s.chat_scroll.max_offset().height));
    assert!(h.mark_bounds(&format!("live-card-{key}")).is_none(), "at the end the page is more than a screen above the viewport: its row is not built, so no card either");

    let visible_h = f32::from(list.size.height);
    let edge = f32::from(list.top()) + visible_h * 2.;
    let target = edge - HEADER / 2.;
    let mut card = None;
    for _ in 0..10 {
        let got = h.mark_bounds(&format!("live-card-{key}"));
        let aim = match got {
            Some(bounds) => f32::from(bounds.top()),
            None => f32::from(h.bounds("chat-rows").top()) + h.read(|s| s.open_heights().borrow().offset(25)),
        };
        let shift = aim - target;
        if got.is_some() && shift.abs() <= 1. {
            card = got;
            break;
        }
        let y = f32::from(h.read(|s| s.chat_scroll.offset().y));
        let max = f32::from(h.read(|s| s.chat_scroll.max_offset().height));
        h.read(|s| s.chat_scroll.set_offset(point(px(0.), px((y - shift).max(-max).min(0.)))));
        h.pump();
        card = h.mark_bounds(&format!("live-card-{key}"));
    }
    let card = card.unwrap_or_else(|| panic!("the page is a card there:\n{}", h.text_snapshot()));
    assert!((f32::from(card.top()) - (edge - HEADER / 2.)).abs() <= 1., "the card's top is half a header inside the window's edge: {card:?} edge {edge}");
    assert!(f32::from(card.top()) + HEADER > edge, "…and the page's place would start past it: {card:?}");

    for frame in 0..8 {
        h.pump();
        assert!(!h.read(|s| s.state.live.is_live(&key)) && h.read(|s| s.state.live.wanted.is_empty() && s.live_slots.borrow().entries.is_empty()), "frame {frame}: the page stays its card: {}", live_words(&mut h));
    }
    assert!(h.mark_bounds(&format!("live-card-{key}")).is_some() && h.mark_bounds(&format!("live-{key}")).is_none(), "…and it is the card that is drawn");
}

#[gpui::test]
fn the_frame_says_where_the_composer_and_the_new_messages_pill_are(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-foot", W, H);
    let mut messages = vec![page_message(1, "page one")];
    for i in 1..=40 {
        messages.push(user_message(i + 1, &format!("Filler message {i}")));
    }
    open_manta(&mut h, messages);
    let key = "live-0-0-0";
    let list = h.bounds("chat-list");
    h.wheel_up(list.center(), 60, 10.0);
    assert!(h.read(|s| s.state.live.visible() == vec![key.to_owned()] && !s.state.live.covered), "the page is live at the top of the transcript: {}", live_words(&mut h));
    let composer = h.bounds("chat-composer");
    let reported = h.read(|s| f32::from(s.chat_composer_h.get()));
    assert!(reported > 0. && (reported - f32::from(composer.size.height)).abs() <= 1.5, "the composer's height is what the frame measured (the band's own hairline is outside the canvas): {reported} vs {composer:?}");
    assert!(composer.top() >= list.bottom() - px(0.5), "the composer band starts where the transcript's scroll area ends: {composer:?} list {list:?}");
    assert_eq!(h.read(|s| s.live_pill.get()), None, "no pill shows, so none is reported");
    assert!(h.mark_bounds("chat-new-messages").is_none(), "…and none is drawn");

    h.dispatch(Msg::TurnStarted("harbor".into()));
    h.dispatch(Msg::ChatEvent("harbor".into(), sandbar_ui::model::StreamEvent::Text("A reply that arrives while the reader is away. ".repeat(4))));
    assert!(h.read(|s| s.chat_follow.unseen && !s.chat_follow.following), "the new content is unseen");
    let pill = h.bounds("chat-new-messages");
    assert!(pill.bottom() <= composer.top(), "the pill sits above the composer: {pill:?} {composer:?}");
    let top = h.read(|s| s.live_pill.get()).expect("the pill's top is reported while it shows");
    assert!((top - f32::from(pill.top())).abs() <= 1.5 && top < f32::from(composer.top()), "…where the frame laid it out, above the composer's top: {top} pill {pill:?} composer {composer:?}");
    assert!(h.read(|s| s.state.live.is_live(key) && !s.state.live.covered), "the page is still live: it is cut above the pill, not detached: {}", live_words(&mut h));

    h.click("chat-new-messages");
    assert!(h.read(|s| s.chat_follow.following && !s.chat_follow.unseen), "back at the end");
    assert!(h.mark_bounds("chat-new-messages").is_none(), "the pill is gone:\n{}", h.text_snapshot());
    assert_eq!(h.read(|s| s.live_pill.get()), None, "…and nothing is reported for it any more");
}

#[gpui::test]
fn a_link_out_of_a_page_is_handed_to_the_system_browser_and_nothing_else_changes(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-link", W, H);
    open_manta(&mut h, vec![page_message(1, "page one"), user_message(2, "thanks")]);
    assert!(h.read(|s| s.state.live.visible() == vec!["live-0-0-0".to_owned()]), "the page is shown: {}", live_words(&mut h));
    assert!(h.effects().iter().all(|e| !matches!(e, Effect::OpenExternal(_))), "nothing was opened yet");

    h.dispatch(Msg::OpenExternal("https://example.com/a?b=1".into()));
    let opens: Vec<Effect> = h.effects().into_iter().filter(|e| matches!(e, Effect::OpenExternal(_))).collect();
    assert!(matches!(opens.as_slice(), [Effect::OpenExternal(Open::Url(url))] if url == "https://example.com/a?b=1"), "the URL is handed to the system's open: {opens:?}");
    assert!(h.read(|s| s.state.live.visible() == vec!["live-0-0-0".to_owned()] && !s.state.live.covered), "the page is still shown, nothing else moved: {}", live_words(&mut h));
    assert!(h.mark_bounds("live-live-0-0-0").is_some(), "its place is where it was");
}

fn live_words(h: &mut Harness) -> String {
    h.read(|s| format!("{:?}", s.state.live))
}

#[gpui::test]
fn at_most_two_pages_are_live_in_a_long_chat_with_five_html_messages(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-pool", W, H);
    let mut messages = Vec::new();
    let mut id = 1;
    for n in 1..=5 {
        messages.push(page_message(id, &format!("page {n}")));
        id += 1;
        for i in 1..=4 {
            messages.push(user_message(id, &format!("Filler {n}.{i}")));
            id += 1;
        }
    }
    open_manta(&mut h, messages);
    let mut seen_live = 0;
    let mut max_wanted = 0;
    let max = f32::from(h.read(|s| s.chat_scroll.max_offset().height));
    for step in 0..=24 {
        let offset = -(max * step as f32 / 24.);
        h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(offset))));
        h.pump();
        let live = h.read(|s| s.state.live.live.clone());
        let wanted = h.read(|s| s.state.live.wanted.clone());
        assert!(live.len() <= 2, "at most two pages are live (step {step}): {live:?} of {wanted:?}");
        assert!(live.iter().all(|k| wanted.contains(k)), "only pages inside the live window are live (step {step}): {live:?} of {wanted:?}");
        max_wanted = max_wanted.max(wanted.len());
        seen_live = seen_live.max(live.len());
    }
    assert!(max_wanted >= 3, "the pool was exercised: some step had three or more pages inside the live window (wanted at most {max_wanted})");
    assert_eq!(seen_live, 2, "and two pages were live at once");
}

#[gpui::test]
fn clicking_open_in_browser_on_the_card_dispatches_the_open(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-open", W, H);
    open_manta(&mut h, vec![page_message(1, "page one"), user_message(2, "thanks")]);
    assert!(h.read(|s| s.state.live.is_live("live-0-0-0")), "a page in view is live: {}", live_words(&mut h));
    assert!(h.mark_bounds("live-live-0-0-0").is_some() && h.mark_bounds("live-card-live-0-0-0").is_none(), "its place is drawn, no card");
    assert!(h.effects().iter().all(|e| !matches!(e, Effect::OpenExternal(_))), "nothing was opened before the click");

    h.dispatch(Msg::LiveAttachFailed("live-0-0-0".into()));
    let card = h.mark_bounds("live-card-live-0-0-0").expect("the card stands in the page's place");
    assert!(h.mark_bounds("live-live-0-0-0").is_none(), "…and the page's place is gone");
    assert!(h.read(|s| s.state.live.is_live("live-0-0-0") && s.state.live.visible().is_empty()), "still live, not shown: {}", live_words(&mut h));
    assert!(h.has_text("<!-- page one -->"), "the card shows the page's lines:\n{}", h.text_snapshot());
    assert!(h.has_text(strings::t("livehtml.failed")), "…and says why:\n{}", h.text_snapshot());
    let list = h.bounds("chat-list");
    assert!(card.top() >= list.top() - px(1.) && card.bottom() <= list.bottom() + px(1.), "the card is in the viewport, where a click lands: card {card:?} list {list:?}");

    h.click("live-open-live-0-0-0");
    let opens: Vec<Effect> = h.effects().into_iter().filter(|e| matches!(e, Effect::OpenExternal(_))).collect();
    assert!(matches!(opens.as_slice(), [Effect::OpenExternal(Open::Html(key, body))] if key == "live-0-0-0" && body == "<!-- page one -->\n<h1>page one</h1>\n<p>A page the agent wrote.</p>"), "the click dispatched the open with the page's HTML (the fence's text, no fence): {opens:?}");
}

#[gpui::test]
fn a_message_that_is_only_an_html_path_of_the_workspace_is_that_page(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-file", W, H);
    let dir = std::env::temp_dir().join(format!("sandbar-live-events-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("reports")).unwrap();
    let file = dir.join("reports").join("chart.html");
    std::fs::write(&file, "<!doctype html>\n<title>Chart</title>\n<p>chart</p>\n").unwrap();
    let workspace = dir.canonicalize().unwrap();
    h.fake.set_workspace("harbor", &workspace.to_string_lossy());
    h.tick();
    let messages = vec![
        json!({"id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "./reports/chart.html", "status": "done"}),
        json!({"id": 2, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "reports/missing.html", "status": "done"}),
        user_message(3, "thanks"),
    ];
    open_manta(&mut h, messages);
    assert!(h.read(|s| s.state.live.is_live("live-0-0-0") && s.state.live.wanted.len() == 1), "the path is a page, live in view; the missing file is no page: {}", live_words(&mut h));
    assert!(h.has_text("reports/missing.html"), "a path that is no file of the workspace stays a plain paragraph:\n{}", h.text_snapshot());

    h.dispatch(Msg::LiveAttachFailed("live-0-0-0".into()));
    assert!(h.has_text("chart.html"), "the card is named after the file:\n{}", h.text_snapshot());
    assert!(h.has_text("<title>Chart</title>"), "…and shows its first lines:\n{}", h.text_snapshot());
    assert_eq!(h.text_bounds_all(strings::t("livehtml.open")).len(), 1, "one card, one open control");

    h.read(|s| s.chat_scroll.set_offset(point(px(0.), px(0.))));
    h.pump();
    h.click("live-open-live-0-0-0");
    let opens: Vec<Effect> = h.effects().into_iter().filter(|e| matches!(e, Effect::OpenExternal(_))).collect();
    assert!(matches!(opens.as_slice(), [Effect::OpenExternal(Open::Path(path))] if path == &file.canonicalize().unwrap()), "the open names the workspace file: {opens:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn a_message_that_is_only_an_html_path_is_no_page_while_the_project_has_no_workspace(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-no-workspace", W, H);
    let file = std::env::temp_dir().join(format!("sandbar-anywhere-{}.html", std::process::id()));
    let _ = std::fs::remove_file(&file);
    std::fs::write(&file, "<!doctype html>\n<title>Anywhere</title>\n<p>out</p>\n").unwrap();
    let path = file.to_string_lossy().to_string();
    h.fake.set_workspace("harbor", "");
    h.tick();
    assert_eq!(h.read(|s| s.state.selected_project().map(|p| p.workspace.clone())), Some(String::new()), "the project has no workspace");
    let messages = vec![
        json!({"id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": path, "status": "done"}),
        page_message(2, "page two"),
        user_message(3, "thanks"),
    ];
    open_manta(&mut h, messages);
    assert_eq!(h.read(|s| s.state.live.wanted.clone()), vec!["live-1-0-0".to_owned()], "only the inline block is a page: {}", live_words(&mut h));
    assert!(h.read(|s| s.state.live.is_live("live-1-0-0") && !s.state.live.is_live("live-0-0-0")), "…live in view, and the path message is not: {}", live_words(&mut h));
    assert!(h.mark_bounds("live-live-1-0-0").is_some(), "the inline page's place is drawn:\n{}", h.text_snapshot());
    assert!(h.mark_bounds("live-card-live-0-0-0").is_none() && h.mark_bounds("live-live-0-0-0").is_none(), "the path message has neither a card nor a page's place:\n{}", h.text_snapshot());
    assert!(h.has_text(&file.file_name().unwrap().to_string_lossy()), "the path stays a plain paragraph:\n{}", h.text_snapshot());
    assert!(!h.has_text("<title>Anywhere</title>"), "…and no card shows the file's lines:\n{}", h.text_snapshot());
    assert_eq!(h.text_bounds_all(strings::t("livehtml.open")).len(), 1, "one open control, on the inline page's header:\n{}", h.text_snapshot());
    let _ = std::fs::remove_file(&file);
}

fn kept_pages(h: &mut Harness) -> std::sync::Arc<sandbar_ui::ui::live::Kept> {
    h.read(|s| s.live_pages.borrow().as_ref().map(std::sync::Arc::clone).expect("the chat kept its pages"))
}

fn served(h: &mut Harness, uri: String) -> (u16, String, std::path::PathBuf) {
    let pages = kept_pages(h);
    let root = pages.pages.workspace.clone();
    let r = sandbar_ui::livehtml::respond(&pages.pages, &uri);
    (r.status().as_u16(), String::from_utf8_lossy(&r.body()).into_owned(), root)
}

#[gpui::test]
fn a_changed_workspace_rebuilds_the_pages_of_the_same_transcript(cx: &mut TestAppContext) {
    use sandbar_ui::livehtml::{SCHEME, encode_path};
    let mut h = Harness::open(cx, "live-workspace", W, H);
    let base = std::env::temp_dir().join(format!("sandbar-live-events-workspace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (a, b) = (base.join("a"), base.join("b"));
    for (dir, files) in [(&a, [("one.html", "<p>one from a</p>"), ("reports/chart.html", "<p>chart from a</p>")]), (&b, [("two.html", "<p>two from b</p>"), ("reports/chart.html", "<p>chart from b</p>")])] {
        std::fs::create_dir_all(dir.join("reports")).unwrap();
        for (rel, text) in files {
            std::fs::write(dir.join(rel), text).unwrap();
        }
    }
    let (a, b) = (a.canonicalize().unwrap(), b.canonicalize().unwrap());
    h.fake.set_workspace("harbor", &a.to_string_lossy());
    h.tick();
    let messages = vec![
        json!({"id": 1, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "one.html", "status": "done"}),
        json!({"id": 2, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "two.html", "status": "done"}),
        json!({"id": 3, "at": "2026-01-02T08:01:00Z", "role": "assistant", "text": "reports/chart.html", "status": "done"}),
        user_message(4, "thanks"),
    ];
    open_manta(&mut h, messages);
    assert_pages_live(&mut h, &["live-0-0-0", "live-2-0-0"], "under the first workspace");
    assert!(h.mark_bounds("live-live-1-0-0").is_none() && h.mark_bounds("live-card-live-1-0-0").is_none(), "`two.html` has neither a page's place nor a card:\n{}", h.text_snapshot());
    assert_eq!(served(&mut h, format!("{SCHEME}://ws/reports/chart.html")), (200, "<p>chart from a</p>".to_owned(), a.clone()), "the chart is the first workspace's");
    assert_eq!(served(&mut h, format!("{SCHEME}://ws/two.html")).0, 404, "nothing of that name there");
    let before = kept_pages(&mut h);
    assert_eq!(before.pages.workspace, a);
    h.tick();
    assert!(std::sync::Arc::ptr_eq(&before, &kept_pages(&mut h)), "nothing changed: the kept pages are kept");

    h.fake.set_workspace("harbor", &b.to_string_lossy());
    h.tick();
    assert_eq!(h.read(|s| s.state.selected_project().map(|p| p.workspace.clone())), Some(b.to_string_lossy().to_string()), "the project row has the new workspace");
    let after = kept_pages(&mut h);
    assert!(!std::sync::Arc::ptr_eq(&before, &after) && after.pages.workspace == b, "the pages were rebuilt under the new root: {}", after.pages.workspace.display());
    assert_eq!(h.read(|s| s.state.live.wanted.clone()), vec!["live-1-0-0", "live-2-0-0"], "the pages are the new workspace's: {}", live_words(&mut h));
    assert_eq!(h.read(|s| s.state.live.visible()), vec!["live-1-0-0", "live-2-0-0"], "…live and shown: {}", live_words(&mut h));
    let mut kept = pages_kept(&mut h);
    kept.sort();
    assert_eq!(kept, vec![("live-1-0-0".to_owned(), true), ("live-2-0-0".to_owned(), true)], "the webviews kept are `two.html`'s and the chart's, both shown; none is `one.html`'s: {:?}", h.read(|s| s.live_slots.borrow().clone()));
    assert!(h.mark_bounds("live-live-1-0-0").is_some() && h.mark_bounds("live-card-live-1-0-0").is_none(), "`two.html` is drawn in its page's place:\n{}", h.text_snapshot());
    assert!(h.mark_bounds("live-live-0-0-0").is_none() && h.mark_bounds("live-card-live-0-0-0").is_none(), "`one.html` has neither a page's place nor a card:\n{}", h.text_snapshot());
    assert_eq!(served(&mut h, format!("{SCHEME}://ws/reports/chart.html")), (200, "<p>chart from b</p>".to_owned(), b.clone()), "the chart is the new workspace's");
    assert_eq!(served(&mut h, format!("{SCHEME}://ws/two.html")).0, 200, "`two.html` is served now");
    assert_eq!(served(&mut h, format!("{SCHEME}://ws/one.html")).0, 404, "the old root's file is not in the new one");
    assert_eq!(served(&mut h, format!("{SCHEME}://ws/{}", encode_path(&a.join("one.html")))).0, 403, "…and by its absolute path it is outside the workspace, as the guard refuses any file outside it");
    let open = h.bounds("live-open-live-2-0-0");
    let list = h.bounds("chat-list");
    assert!(open.top() >= list.top() && open.bottom() <= list.bottom(), "the open control is in the viewport, where a click lands: control {open:?} list {list:?}");
    h.click("live-open-live-2-0-0");
    let opens: Vec<Effect> = h.effects().into_iter().filter(|e| matches!(e, Effect::OpenExternal(_))).collect();
    assert!(matches!(opens.as_slice(), [Effect::OpenExternal(Open::Path(path))] if path == &b.join("reports").join("chart.html")), "the open names the new workspace's file: {opens:?}");
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui::test]
fn opening_the_reject_sheet_hides_a_live_page_and_closing_it_shows_it_again(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-sheet", W, H);
    open_manta(&mut h, vec![page_message(1, "page one"), user_message(2, "thanks")]);
    let list = h.bounds("chat-list");
    h.wheel_up(list.center(), 60, 10.0);
    let key = "live-0-0-0";
    assert!(h.read(|s| s.state.live.visible() == vec![key.to_owned()] && !s.state.live.covered), "the page is live and shown: {}", live_words(&mut h));
    assert!(h.read(|s| s.live_slots.borrow().attached(key)), "…its webview is in the host view: {:?}", h.read(|s| s.live_slots.borrow().clone()));

    h.dispatch(Msg::OpenSheet(Sheet::Reject { task: "t-waiting".into(), reason: String::new(), error: None }));
    assert!(h.has_text(strings::t("task.reject_title")), "the reject sheet is open:\n{}", h.text_snapshot());
    assert!(h.read(|s| s.state.live.covered && s.state.live.visible().is_empty()), "…so every page is hidden: {}", live_words(&mut h));
    assert!(h.read(|s| s.state.live.is_live(key)), "…but the page is still live: it comes back with the sheet's close");
    assert!(h.mark_bounds("live-live-0-0-0").is_some(), "its place stays in the column meanwhile");
    assert!(h.read(|s| !s.live_slots.borrow().attached(key) && s.live_slots.borrow().has(key)), "its webview is taken out of the host view and kept: {:?}", h.read(|s| s.live_slots.borrow().clone()));

    h.click("sheet-cancel");
    assert!(!h.has_text(strings::t("task.reject_title")), "the sheet closed");
    assert!(h.read(|s| !s.state.live.covered && s.state.live.visible() == vec![key.to_owned()]), "the page is shown again: {}", live_words(&mut h));
    assert!(h.read(|s| s.live_slots.borrow().attached(key)), "…its webview is back in the host view, the same one: {:?}", h.read(|s| s.live_slots.borrow().clone()));

    h.click("permission-menu");
    assert!(h.read(|s| s.state.live.covered && s.state.live.visible().is_empty()), "a menu covers the page: {}", live_words(&mut h));
    assert!(!h.read(|s| s.live_slots.borrow().attached(key)), "…its webview out of the host view");
    h.click_at(point(px(300.), px(450.)));
    assert!(h.read(|s| !s.state.live.covered && s.state.live.visible() == vec![key.to_owned()]), "and it is shown again once the menu closed: {}", live_words(&mut h));
    assert!(h.read(|s| s.live_slots.borrow().attached(key)), "…with its webview back in");
}

#[gpui::test]
fn a_tooltip_hides_a_live_page_until_it_goes_away(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-tooltip", W, H);
    open_manta(&mut h, vec![page_message(1, "page one"), user_message(2, "thanks")]);
    let key = "live-0-0-0";
    assert!(h.read(|s| s.state.live.visible() == vec![key.to_owned()] && !s.state.live.covered && s.live_slots.borrow().attached(key)), "the page is shown: {}", live_words(&mut h));

    let grip = h.bounds("rail-grip");
    h.mouse_move(grip.center());
    h.pump();
    assert!(!h.read(|s| s.state.live.covered), "the delay has not passed: nothing covers yet");
    h.advance(600);
    assert!(h.has_text(strings::t("rail.grip")), "the tooltip is painted:\n{}", h.text_snapshot());
    assert!(h.read(|s| s.state.live.tooltip && s.state.live.covered && s.state.live.visible().is_empty()), "so every page is hidden: {}", live_words(&mut h));
    assert!(!h.read(|s| s.live_slots.borrow().attached(key)), "…its webview out of the host view");
    assert!(h.read(|s| s.state.live.is_live(key)), "…and the page is still live");

    let over_chat = h.bounds("chat-list").center();
    h.mouse_move(over_chat);
    h.pump();
    h.pump();
    assert!(!h.has_text(strings::t("rail.grip")), "the tooltip is gone:\n{}", h.text_snapshot());
    assert!(h.read(|s| !s.state.live.tooltip && !s.state.live.covered && s.state.live.visible() == vec![key.to_owned()]), "the page is shown again: {}", live_words(&mut h));
    assert!(h.read(|s| s.live_slots.borrow().attached(key)), "…its webview back in the host view");
}

#[gpui::test]
fn a_page_s_wheel_delta_scrolls_the_chat_the_way_the_wheel_does(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-wheel", W, H);
    let mut messages = vec![page_message(1, "page one")];
    for i in 1..=40 {
        messages.push(user_message(i + 1, &format!("Filler message {i}")));
    }
    open_manta(&mut h, messages);
    let max = h.read(|s| f32::from(s.chat_scroll.max_offset().height));
    assert!(max > 1000., "a chat longer than its viewport: {max}");
    let list = h.bounds("chat-list");
    h.wheel_up(list.center(), 60, 10.0);
    assert_eq!(h.read(|s| f32::from(s.chat_scroll.offset().y)), 0., "the chat is at its top");

    h.dispatch(Msg::LiveWheel(40.));
    assert_eq!(h.read(|s| f32::from(s.chat_scroll.offset().y)), -40., "towards the newer messages, like a wheel over the chat");
    h.dispatch(Msg::LiveWheel(25.5));
    assert_eq!(h.read(|s| f32::from(s.chat_scroll.offset().y)), -65.5);

    h.dispatch(Msg::LiveWheel(-30.));
    assert_eq!(h.read(|s| f32::from(s.chat_scroll.offset().y)), -35.5, "towards the older messages");
    h.dispatch(Msg::LiveWheel(-100.));
    assert_eq!(h.read(|s| f32::from(s.chat_scroll.offset().y)), 0., "clamped at the chat's top, not past it");
    h.dispatch(Msg::LiveWheel(1e6));
    let bottom = h.read(|s| f32::from(s.chat_scroll.max_offset().height));
    assert_eq!(h.read(|s| f32::from(s.chat_scroll.offset().y)), -bottom);
}

#[gpui::test]
fn leaving_the_chat_detaches_every_live_page(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-leave", W, H);
    open_manta(&mut h, vec![page_message(1, "page one"), user_message(2, "thanks")]);
    let list = h.bounds("chat-list");
    h.wheel_up(list.center(), 60, 10.0);
    assert!(h.read(|s| s.state.live.is_live("live-0-0-0")), "live before leaving: {}", live_words(&mut h));
    assert!(h.read(|s| s.live_slots.borrow().attached("live-0-0-0")), "…with its webview in the host view: {:?}", h.read(|s| s.live_slots.borrow().clone()));

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-waiting".into())));
    assert!(h.read(|s| s.state.live.live.is_empty() && s.state.live.visible().is_empty()), "a task tab over the chat detaches the page: {}", live_words(&mut h));
    assert!(h.read(|s| !s.live_slots.borrow().has("live-0-0-0")), "…its webview off the window, none kept: {:?}", h.read(|s| s.live_slots.borrow().clone()));

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Chat));
    assert!(h.read(|s| s.state.live.is_live("live-0-0-0")), "back on the chat, the page is live again: {}", live_words(&mut h));
    assert!(h.read(|s| s.live_slots.borrow().attached("live-0-0-0")), "…with a webview made anew: {:?}", h.read(|s| s.live_slots.borrow().clone()));

    h.dispatch(Msg::PickSession("harbor".into(), "s-kelp".into()));
    assert!(h.read(|s| s.state.live.live.is_empty()), "another session detaches it: {}", live_words(&mut h));
    assert!(h.read(|s| s.live_slots.borrow().entries.is_empty()), "…and nothing stays for it: {:?}", h.read(|s| s.live_slots.borrow().clone()));
}

fn pages_kept(h: &mut Harness) -> Vec<(String, bool)> {
    h.read(|s| s.live_slots.borrow().entries.iter().map(|s| (s.key.clone(), s.attached)).collect())
}

fn assert_pages_gone(h: &mut Harness, keys: &[&str], how: &str) {
    assert!(h.read(|s| s.state.live.live.is_empty() && s.state.live.visible().is_empty()), "{how}: the reducer names nothing live: {}", live_words(h));
    assert!(h.read(|s| s.live_slots.borrow().entries.is_empty()), "{how}: every webview is off the window, none kept for a comeback: {:?}", h.read(|s| s.live_slots.borrow().clone()));
    for key in keys {
        assert!(h.mark_bounds(&format!("live-{key}")).is_none(), "{how}: the chat's page {key} is not drawn under the tab");
    }
}

fn assert_pages_live(h: &mut Harness, keys: &[&str], how: &str) {
    assert_eq!(h.read(|s| s.state.live.visible()), keys.iter().map(|k| k.to_string()).collect::<Vec<_>>(), "{how}: live and shown: {}", live_words(h));
    assert_eq!(pages_kept(h), keys.iter().map(|k| (k.to_string(), true)).collect::<Vec<_>>(), "{how}: their webviews are in the host view, made anew: {:?}", h.read(|s| s.live_slots.borrow().clone()));
    for key in keys {
        assert!(h.mark_bounds(&format!("live-{key}")).is_some(), "{how}: the page {key} is drawn in its place again");
    }
}

#[gpui::test]
fn another_tab_over_the_chat_takes_every_live_page_off_the_window(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "live-other-tab", W, H);
    open_manta(&mut h, vec![page_message(1, "page one"), page_message(2, "page two"), user_message(3, "thanks")]);
    let keys = ["live-0-0-0", "live-1-0-0"];
    assert_pages_live(&mut h, &keys, "two pages in view");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-waiting".into())));
    assert!(h.read(|s| matches!(s.state.active_of("harbor"), CentreTab::Task(_))));
    assert_pages_gone(&mut h, &keys, "a task tab over the chat");
    h.click("close-task:t-waiting");
    assert!(h.read(|s| matches!(s.state.active_of("harbor"), CentreTab::Chat)), "the tab closed onto the chat");
    assert_pages_live(&mut h, &keys, "back on the chat");

    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    h.click("know-app:knowledge/scroll.md");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Knowledge { .. }));
    assert_pages_gone(&mut h, &keys, "the knowledge reader over the chat");
    h.keys("cmd-w");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Chat), "the reader closed onto the chat");
    assert_pages_live(&mut h, &keys, "back from the reader");

    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::File { repo: "app".into(), path: "README.txt".into() }));
    assert_pages_gone(&mut h, &keys, "a file tab over the chat");
    h.dispatch(Msg::OpenTab("harbor".into(), CentreTab::Task("t-waiting".into())));
    h.click("ctab-file:app:README.txt");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::File { .. }), "the file tab is the active one");
    assert_pages_gone(&mut h, &keys, "from one tab to another");
    h.click("close-file:app:README.txt");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Task(_)), "closing the file tab lands on the task tab");
    assert_pages_gone(&mut h, &keys, "closing one tab onto another");
    h.click("close-task:t-waiting");
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Chat), "the last tab closed onto the chat");
    assert_pages_live(&mut h, &keys, "back on the chat, the tabs closed");

    h.fake.remove_project("harbor");
    h.fake.remove_project("driftwood");
    h.tick();
    assert!(h.read(|s| s.state.projects.is_empty() && s.state.selected_id().is_none()), "no project is left");
    assert_pages_gone(&mut h, &keys, "the last project gone");
}
