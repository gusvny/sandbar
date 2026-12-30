fn orca_base64() -> String {
    sandbar_ui::attach::base64(include_bytes!("../../core/tests/fixtures/orca.png"))
}

fn sent_row(id: &str, name: &str, media_type: &str, bytes: u64, note: &str, path: &str, data: Option<String>) -> serde_json::Value {
    let mut v = json!({"id": id, "name": name, "media_type": media_type, "bytes": bytes, "from": "assistant", "note": note, "path": path});
    if let Some(data) = data {
        v["data"] = json!(data);
    }
    v
}

fn sent(id: &str, name: &str, media_type: &str, bytes: u64, note: &str, path: &str) -> sandbar_ui::sent::SentFile {
    sandbar_ui::sent::SentFile { id: id.into(), name: name.into(), media_type: media_type.into(), bytes, note: Some(note.into()), path: path.into() }
}

fn files_of(h: &mut Harness) -> Vec<(String, String)> {
    h.read(|s| {
        s.state.chat("harbor").items.iter().filter_map(|i| match i { sandbar_ui::state::ChatItem::Assistant { parts, .. } => Some(sandbar_ui::state::assistant_files(parts).map(|f| (f.id.clone(), f.name.clone())).collect::<Vec<_>>()), _ => None }).flatten().collect()
    })
}

fn wait_until(h: &mut Harness, what: &str, ready: impl Fn(&mut Harness) -> bool) {
    for _ in 0..80 {
        h.pump();
        h.tick();
        if ready(h) {
            return;
        }
    }
    panic!("{what}:\n{}", h.text_snapshot());
}

fn word_near(h: &mut Harness, word: &str, anchor: &str) -> Bounds<Pixels> {
    let anchor_at = h.text_bounds(anchor).unwrap_or_else(|| panic!("{anchor} is on screen:\n{}", h.text_snapshot()));
    h.painted().into_iter().filter(|p| p.text.trim() == word).map(|p| p.bounds).min_by(|a, b| {
        let da = (a.center().y - anchor_at.center().y).abs() + (a.center().x - anchor_at.center().x).abs();
        let db = (b.center().y - anchor_at.center().y).abs() + (b.center().x - anchor_at.center().x).abs();
        da.partial_cmp(&db).unwrap()
    }).unwrap_or_else(|| panic!("{word} is on screen near {anchor}:\n{}", h.text_snapshot()))
}

fn scroll_until_text_inside(h: &mut Harness, needle: &str, outer_id: &str) {
    let list = h.bounds(outer_id);
    let pane = h.bounds("chat-pane");
    let at = point(pane.right() - px(12.), pane.top() + px(100.));
    for _ in 0..16 {
        if h.text_bounds(needle).is_some_and(|b| b.top() >= list.top() && b.bottom() <= list.bottom()) {
            return;
        }
        h.wheel(at, 2, 12.);
    }
    panic!("{needle} never came inside {outer_id}: {:?} {:?}", h.text_bounds(needle), list);
}

fn picture_held(h: &mut Harness, chat: &str, id: &str, height: u32) -> bool {
    h.read(|s| s.pictures.held(chat, id, height).is_some())
}

#[gpui::test]
fn an_assistant_picture_shows_as_a_thumbnail_and_a_file_as_a_card_whose_actions_open_reveal_copy_and_save(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "sent-live", W, H);
    h.fake.set_sent_files("s-orca", vec![
        sent_row("att-1", "render.png", "image/png", 11_706, "the render", "/data/attachments/att-1.png", Some(orca_base64())),
        sent_row("att-2", "Widget.3mf", "model/3mf", 2048, "the lid, as asked", "/data/attachments/att-2.3mf", None),
    ]);
    let key = "s-orca";
    h.send(Msg::TurnStarted(key.into()));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Tool { phase: "start".into(), name: "send".into(), summary: String::new(), description: None, arguments: None }));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Tool { phase: "end".into(), name: "send".into(), summary: "Sent to the chat: render.png (image/png, 11.5 KB); Widget.3mf (model/3mf, 2.0 KB).".into(), description: None, arguments: None }));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Attachment(sent("att-1", "render.png", "image/png", 11_706, "the render", "/data/attachments/att-1.png"))));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Attachment(sent("att-2", "Widget.3mf", "model/3mf", 2048, "the lid, as asked", "/data/attachments/att-2.3mf"))));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Text("Here is the render.".into())));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "usage": {"input": 10, "output": 5, "cached": 0}}))));
    h.pump();

    assert_eq!(files_of(&mut h), vec![("att-1".to_owned(), "render.png".to_owned()), ("att-2".to_owned(), "Widget.3mf".to_owned())], "the files stand under the message that sent them");
    wait_until(&mut h, "the picture is decoded at the height it is drawn", |h| picture_held(h, key, "att-1", sandbar_ui::pictures::BUBBLE_HEIGHT));
    let tile = h.bounds("sent-picture-att-1");
    assert_eq!(tile.size.height, px(sandbar_ui::ui::chat::attachments::PICTURE_HEIGHT), "the picture is drawn 96 px tall");
    assert!(tile.size.width > px(100.) && tile.size.width <= px(154.), "a 400x300 picture keeps its proportions: {tile:?}");
    assert!(h.has_text("Here is the render."), "the text after the files is on screen: {}", h.text_snapshot());

    scroll_until_text_inside(&mut h, "Save as…", "chat-list");
    let tile = h.bounds("sent-picture-att-1");
    let list = h.bounds("chat-list");
    let words: Vec<String> = h.painted().into_iter().filter(|p| p.bounds.top() >= tile.top() && p.bounds.bottom() <= list.bottom()).map(|p| p.text.trim().to_owned()).filter(|t| !t.is_empty()).collect();
    for word in ["Widget.3mf", "3MF", "model", "2.0k", "the lid, as asked", "Open", "Reveal in Finder", "Copy path", "Save as…"] {
        assert!(words.iter().any(|w| w.contains(word)), "the card says {word:?}: {words:?}");
    }
    let open = word_near(&mut h, "Open", "Save as…");
    assert!(open.top() >= tile.bottom() && open.bottom() - tile.bottom() < px(200.), "the card's actions sit under the picture tile, a compact block: tile {tile:?} open {open:?}");
    h.click_at(open.center());
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Viewer { ref path } if path == "/data/attachments/att-2.3mf"), "Open on a card with a viewer opens it inside sandbar, like the card's name: {:?}", h.read(|s| s.state.active_of("harbor")));
    h.click("viewer-close");
    h.pump();
    scroll_until_text_inside(&mut h, "Save as…", "chat-list");
    let at = word_near(&mut h, "Reveal in Finder", "Save as…").center();
    h.click_at(at);
    assert!(h.effects().contains(&Effect::OpenExternal(Open::Reveal("/data/attachments/att-2.3mf".into()))), "Reveal opens the Finder on the copy: {:?}", h.effects());
    assert_eq!(h.clipboard_text(), None, "nothing was copied yet");
    let at = word_near(&mut h, "Copy path", "Save as…").center();
    h.click_at(at);
    assert_eq!(h.clipboard_text(), Some("/data/attachments/att-2.3mf".to_owned()), "Copy path puts the stored copy's path on the clipboard");
    assert!(h.has_text("Copied"), "the copy flashed: {}", h.text_snapshot());
    let at = word_near(&mut h, "Save as…", "Reveal in Finder").center();
    h.click_at(at);
    assert!(h.effects().contains(&Effect::SaveFileAs("/data/attachments/att-2.3mf".to_owned(), "Widget.3mf".to_owned())), "Save as asks for a place for the copy: {:?}", h.effects());

    assert!(!h.has_text(strings::t("file.picture_open")), "no picture view is open yet");
    let tile = h.bounds("sent-picture-att-1");
    assert!(tile.top() >= h.bounds("chat-list").top() && tile.bottom() <= h.bounds("chat-list").bottom(), "the tile is on screen after the scroll: {tile:?}");
    h.click("sent-picture-att-1");
    assert!(h.read(|s| matches!(&s.state.sheet, Some(Sheet::Picture { source: sandbar_ui::state::PictureSource::Attachment { chat, id, .. }, .. }) if chat == "s-orca" && id == "att-1")), "the picture view opens for the picture");
    wait_until(&mut h, "the picture view decodes the picture", |h| picture_held(h, key, "att-1", sandbar_ui::pictures::VIEW_HEIGHT));
    let view = h.bounds("picture-view");
    assert!(view.size.width > px(400.) && view.size.height > px(240.), "the view is a large one: {view:?}");
    assert!(h.has_text("render.png"), "the view names the picture: {}", h.text_snapshot());
    assert!(h.text_bounds_all("render.png").len() >= 1, "the view's title names the picture: {}", h.text_snapshot());
    h.click("sheet-close");
    assert!(h.read(|s| s.state.sheet.is_none()), "Close dismisses the view");
    assert!(!h.has_text(strings::t("file.picture_open")), "and its frame is gone: {}", h.text_snapshot());
    h.click("sent-picture-att-1");
    assert!(h.read(|s| s.state.sheet.is_some()), "it opens again");
    h.dispatch(Msg::Escape);
    assert!(h.read(|s| s.state.sheet.is_none()), "Escape closes the view when the composer does not hold the key");
}

#[gpui::test]
fn a_reloaded_chat_shows_the_sent_files_under_their_message_from_the_session_rows(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "sent-reloaded", W, H);
    h.fake.set_sent_files("s-orca", vec![
        sent_row("att-1", "render.png", "image/png", 11_706, "the render", "/data/attachments/att-1.png", Some(orca_base64())),
        sent_row("att-2", "Widget.3mf", "model/3mf", 2048, "the lid", "/data/attachments/att-2.3mf", None),
    ]);
    h.fake.set_messages(
        "s-orca",
        vec![
            user_message(1, "show me the render"),
            json!({"id": 2, "at": "2026-01-02T08:02:00Z", "role": "assistant", "status": "done", "text": "Here is the render.",
                   "attachments": ["att-1", "att-2"],
                   "tool_calls": [{"name": "send", "arguments": {"paths": ["render.png", "Widget.3mf"]}, "result": "Sent to the chat: render.png; Widget.3mf."}]}),
        ],
    );
    open_session(&mut h, "s-orca");
    assert_eq!(files_of(&mut h), vec![("att-1".to_owned(), "render.png".to_owned()), ("att-2".to_owned(), "Widget.3mf".to_owned())], "the session's rows come back under the message");
    wait_until(&mut h, "the reloaded picture is decoded", |h| picture_held(h, "s-orca", "att-1", sandbar_ui::pictures::BUBBLE_HEIGHT));
    assert_eq!(h.bounds("sent-picture-att-1").size.height, px(96.), "the picture is a thumbnail again");
    assert!(h.has_text("the lid") && h.has_text("Open"), "the card is back with its note and actions: {}", h.text_snapshot());
    scroll_until_text_inside(&mut h, "Save as…", "chat-list");
    let at = word_near(&mut h, "Reveal in Finder", "Save as…").center();
    h.click_at(at);
    assert!(h.effects().contains(&Effect::OpenExternal(Open::Reveal("/data/attachments/att-2.3mf".into()))), "its actions work the same: {:?}", h.effects());
}

#[gpui::test]
fn a_file_the_send_refused_shows_its_reason_on_the_row(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "sent-refused", W, H);
    let key = "s-orca";
    h.send(Msg::TurnStarted(key.into()));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Tool { phase: "start".into(), name: "send".into(), summary: String::new(), description: None, arguments: None }));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Tool { phase: "end".into(), name: "send".into(), summary: "Not sent: nope.txt: does not exist (/work/repo/nope.txt).".into(), description: None, arguments: None }));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Text("That file is not there.".into())));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "usage": {"input": 10, "output": 5, "cached": 0}}))));
    h.pump();
    assert!(files_of(&mut h).is_empty(), "nothing refused stands as a file");
    let i = h.read(|s| s.state.chat("harbor").items.len() - 1);
    let row = h.texts_within(&format!("tool-{i}-0"));
    assert!(row.iter().any(|t| t == "✗") && row.iter().any(|t| t == strings::t("chat.tool.failed_word")), "the refused call reads as a failed row: {row:?}");
    assert!(!row.iter().any(|t| t.contains("does not exist")), "its reason waits for the click, like any other call's result: {row:?}");
    h.click(&format!("tool-click-{i}-0"));
    let opened = h.texts_within(&format!("tool-{i}-0"));
    assert!(opened.iter().any(|t| t.contains("does not exist (/work/repo/nope.txt)")), "the open row shows why the file was not sent: {opened:?}");
}

#[gpui::test]
fn a_file_in_the_files_tab_opens_where_the_preview_lives_as_markdown_a_picture_the_viewer_or_a_card(cx: &mut TestAppContext) {
    let fake = sandbar_ui_core::fixtures::Fake::start();
    fake.set_listing(
        "harbor",
        "app",
        "",
        json!([
            {"name": "README.txt", "kind": "file", "size": 46},
            {"name": "notes.md", "kind": "file", "size": 64},
            {"name": "shot.png", "kind": "file", "size": 11706},
            {"name": "part.3mf", "kind": "file", "size": 4096},
            {"name": "blob.bin", "kind": "file", "size": 8},
            {"name": "docs", "kind": "dir"},
            {"name": "src", "kind": "dir"}
        ]),
    );
    fake.set_doc("harbor", "app", "notes.md", "# Notes\n\nA *markdown* file the rail opens.\n");
    fake.set_file_picture("harbor", "app", "shot.png", &orca_base64());
    fake.set_binary("harbor", "app", "part.3mf");
    fake.set_binary("harbor", "app", "blob.bin");
    let mut h = Harness::reopen(cx, "sent-files-tab", W, H, fake, |_| {});
    h.dispatch(Msg::ShowRail(RailTab::Files));
    h.pump();
    assert!(h.has_text("notes.md") && h.has_text("shot.png") && h.has_text("part.3mf") && h.has_text("blob.bin"), "the new rows are drawn: {}", h.text_snapshot());

    let at = h.text_bounds("notes.md").unwrap().center();
    h.click_at(at);
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "file:app:notes.md", "the file opens in the centre");
    assert_eq!(h.read(|s| s.state.files_selected.clone()), Some(("app".to_owned(), "notes.md".to_owned())), "the tree keeps its selection highlight");
    let body = h.texts_within("file-body");
    assert!(body.iter().any(|t| t == "Notes"), "the heading is drawn as a heading: {body:?}");
    assert!(!h.has_text("*markdown*") && h.has_text("markdown"), "the emphasis is rendered, not shown as marks: {}", h.text_snapshot());
    assert!(h.has_text("A file at the root") == false, "the text of another file is not here");

    let at = h.text_bounds("README.txt").unwrap().center();
    h.click_at(at);
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "file:app:README.txt");
    assert!(h.has_text("A file at the root of the application repository."), "a text file still reads as text: {}", h.text_snapshot());

    let at = h.text_bounds("shot.png").unwrap().center();
    h.click_at(at);
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "file:app:shot.png", "the picture opens in the same place");
    wait_until(&mut h, "the picture file is decoded", |h| h.read(|s| s.pictures.held(&sandbar_ui::ui::app::pictures::file_key("harbor", "app"), "shot.png", sandbar_ui::ui::app::pictures::FILE_HEIGHT).is_some()));
    let open = h.bounds("file-picture-open");
    assert!((open.size.height - px(sandbar_ui::ui::app::pictures::FILE_HEIGHT as f32 + 2.)).abs() <= px(1.), "the picture is drawn 480 px tall inside its 1 px border: {open:?}");
    h.click("file-picture-open");
    assert!(h.read(|s| matches!(&s.state.sheet, Some(Sheet::Picture { source: sandbar_ui::state::PictureSource::File { repo, path, .. }, .. }) if repo == "app" && path == "shot.png")), "the picture view opens for the file");
    wait_until(&mut h, "the file's picture is decoded for the view", |h| picture_held(h, &sandbar_ui::ui::app::pictures::file_key("harbor", "app"), "shot.png", sandbar_ui::pictures::VIEW_HEIGHT));
    assert!(h.bounds("picture-view").size.height > px(240.), "the view shows the file's picture large");
    h.keys("escape");
    assert!(h.read(|s| s.state.sheet.is_none()), "and Escape closes it: the file tab holds no text field that keeps the key");

    let workspace = h.read(|s| s.state.project("harbor").map(|p| p.workspace.clone()).unwrap_or_default());
    let at = h.text_bounds("part.3mf").unwrap().center();
    h.click_at(at);
    let expected = format!("{}/app/part.3mf", workspace.trim_end_matches('/'));
    assert!(matches!(h.read(|s| s.state.active_of("harbor")), CentreTab::Viewer { path } if path == expected), "a 3D model opens the viewer in the same place");
    assert_eq!(h.read(|s| s.state.files_selected.clone()), Some(("app".to_owned(), "part.3mf".to_owned())), "the highlight follows");
    assert!(h.texts().iter().any(|w| w == strings::t("file.kind.3mf")), "the viewer names the kind: {:?}", h.texts());

    let at = h.text_bounds("blob.bin").unwrap().center();
    h.click_at(at);
    assert_eq!(h.read(|s| s.state.active_of("harbor").key()), "file:app:blob.bin", "a kind without a viewer opens as a card in the same place");
    assert_eq!(h.read(|s| s.state.files_selected.clone()), Some(("app".to_owned(), "blob.bin".to_owned())), "the highlight follows");
    for word in ["blob.bin", "BIN", "Reveal in Finder", "Copy path", "Save as…"] {
        assert!(h.has_text(word), "the card says {word:?}: {}", h.text_snapshot());
    }
    let _ = word_near(&mut h, "Open", "Save as…");
    assert!(h.has_text("no viewer here yet"), "the card says why it is a card: {}", h.text_snapshot());
    let expected = format!("{}/app/blob.bin", workspace.trim_end_matches('/'));
    let at = word_near(&mut h, "Open", "Save as…").center();
    h.click_at(at);
    assert!(h.effects().contains(&Effect::OpenExternal(Open::Path(expected.clone().into()))), "Open hands the file's path to the system: {:?} (workspace {workspace:?})", h.effects());
    let at = word_near(&mut h, "Copy path", "Save as…").center();
    h.click_at(at);
    assert_eq!(h.clipboard_text(), Some(expected), "Copy path copies the file's path");
}

type Sent = (String, String, &'static str, u64, &'static str, String);

fn pictures(count: usize) -> Vec<Sent> {
    (1..=count).map(|k| { let id = format!("att-{k}"); (id.clone(), format!("frame{k}.png"), "image/png", 11_706, "", format!("/data/attachments/{id}.png")) }).collect()
}

fn model(id: &str, name: &str, media_type: &'static str, bytes: u64, note: &'static str) -> Sent {
    (id.to_owned(), name.to_owned(), media_type, bytes, note, format!("/data/attachments/{id}.{}", if media_type == "model/3mf" { "3mf" } else { "stl" }))
}

fn send_files(h: &mut Harness, key: &str, files: &[Sent], reply: &str) {
    let orca = orca_base64();
    h.fake.set_sent_files(key, files.iter().map(|(id, name, media_type, bytes, note, path)| sent_row(id, name, media_type, *bytes, note, path, (media_type.starts_with("image/")).then(|| orca.clone()))).collect());
    let names: Vec<&str> = files.iter().map(|(_, name, ..)| name.as_str()).collect();
    h.send(Msg::TurnStarted(key.into()));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Tool { phase: "start".into(), name: "send".into(), summary: String::new(), description: None, arguments: None }));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Tool { phase: "end".into(), name: "send".into(), summary: format!("Sent to the chat: {}.", names.join("; ")), description: None, arguments: None }));
    for (id, name, media_type, bytes, note, path) in files {
        h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Attachment(sent(id, name, media_type, *bytes, note, path))));
    }
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Text(reply.to_owned())));
    h.send(Msg::ChatEvent(key.into(), sandbar_ui::model::StreamEvent::Done(json!({"status": "done", "usage": {"input": 10, "output": 5, "cached": 0}}))));
    h.pump();
    for (id, ..) in files.iter().filter(|(_, _, media_type, ..)| media_type.starts_with("image/")) {
        wait_until(h, &format!("picture {id} decoded"), |h| picture_held(h, key, id, sandbar_ui::pictures::BUBBLE_HEIGHT));
    }
}

#[gpui::test]
fn four_pictures_and_two_model_cards_fill_a_wide_transcript_in_one_row_each_and_the_reply_follows_below(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "sent-files-wide", 1800., H);
    let key = "s-orca";
    let mut files = pictures(4);
    files.push(model("att-5", "timer_parts.3mf", "model/3mf", 47_400, "The parts kit: base, bracket, gear train and the timer's face."));
    files.push(model("att-6", "timer-dz-n1_rain_hood.stl", "model/stl", 131_072, "The rain hood for the DZ-N1 timer."));
    send_files(&mut h, key, &files, "Here are the timer animation frames and the two model files you asked for.");
    let rows = h.bounds("chat-rows");
    assert!(rows.size.width >= px(768.), "the transcript column fits two 380 px cards in one row: {rows:?}");
    let tiles: Vec<Bounds<Pixels>> = (1..=4).map(|k| h.bounds(&format!("sent-picture-att-{k}"))).collect();
    for tile in &tiles {
        assert_eq!(tile.size.height, px(96.), "a tile keeps its height: {tile:?}");
        assert_eq!(tile.size.width, px(128.), "and its proportions: {tile:?}");
        assert!(tile.left() >= rows.left() && tile.right() <= rows.right(), "the tile stays inside the transcript column: {tile:?} vs {rows:?}");
    }
    assert!(tiles.iter().all(|tile| tile.origin.y == tiles[0].origin.y), "four tiles that fit the width share one row, no orphan on a second one: {tiles:?}");
    let a = h.bounds("file-card-att-5");
    let b = h.bounds("file-card-att-6");
    let pa = h.bounds("file-panel-att-5");
    let pb = h.bounds("file-panel-att-6");
    for (card, panel) in [(&a, &pa), (&b, &pb)] {
        assert_eq!(panel, card, "the painted card fills its box: {panel:?} vs {card:?}");
        assert!(card.size.width <= px(380.), "a card is at most 380 px wide: {card:?}");
        assert!(card.size.height >= px(56.) && card.size.height < px(200.), "a card is as tall as its content, not stretched: {card:?}");
        assert!(card.left() >= rows.left() && card.right() <= rows.right(), "the card stays inside the transcript column: {card:?} vs {rows:?}");
    }
    let note_a = h.text_bounds("The parts kit").unwrap();
    let note_b = h.text_bounds("The rain hood").unwrap();
    assert!(note_a.size.height > note_b.size.height, "the first card's note wraps to more lines than the second's, so their contents differ in height: {note_a:?} vs {note_b:?}");
    assert_eq!(pa.origin.y, pb.origin.y, "cards in one row share their top: {pa:?} {pb:?}");
    assert_eq!(pa.size.height, pb.size.height, "and their height: {pa:?} {pb:?}");
    let taller = note_a.size.height - note_b.size.height;
    assert!(pb.bottom() - note_b.bottom() >= px(8.) + taller, "the shorter card's panel is as tall as the taller card, not only as its own content: {pb:?} vs {note_b:?}");
    assert!(b.left() >= a.right(), "the second card stands beside the first: {a:?} {b:?}");
    for panel in [&pa, &pb] {
        let save = h.text_bounds_all("Save as…").into_iter().find(|save| save.left() >= panel.left() && save.right() <= panel.right()).unwrap_or_else(|| panic!("the card's last action word lies inside its border: {panel:?}\n{}", h.text_snapshot()));
        assert!(save.top() >= panel.top() && save.bottom() <= panel.bottom(), "the action row stays inside the card: {save:?} vs {panel:?}");
    }
    let files_bottom = tiles.iter().chain([&a, &b]).map(|part| part.bottom()).max().unwrap();
    let reply = h.text_bounds("Here are the timer").unwrap();
    assert!(reply.top() >= files_bottom, "the reply text starts below the whole files block, never over a card: {reply:?} vs {files_bottom:?}");
    let usage = h.text_bounds_all("5 out").pop().unwrap();
    assert!(usage.top() >= files_bottom, "the usage line starts below the whole files block: {usage:?} vs {files_bottom:?}");
}

#[gpui::test]
fn more_pictures_than_fit_one_row_wrap_on_the_message_width_and_the_cards_under_them_stay_compact(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "sent-files-wrap", W, H);
    let key = "s-orca";
    let mut files = pictures(6);
    files.push(model("att-7", "timer_parts.3mf", "model/3mf", 47_400, "The parts kit: base, bracket, gear train and the timer's face."));
    files.push(model("att-8", "timer-dz-n1_rain_hood.stl", "model/stl", 131_072, "The rain hood for the DZ-N1 timer."));
    send_files(&mut h, key, &files, "Here are the timer animation frames and the two model files you asked for.");
    let rows = h.bounds("chat-rows");
    let tiles: Vec<Bounds<Pixels>> = (1..=6).map(|k| h.bounds(&format!("sent-picture-att-{k}"))).collect();
    for tile in &tiles {
        assert_eq!(tile.size.height, px(96.), "a tile keeps its height: {tile:?}");
        assert!(tile.left() >= rows.left() && tile.right() <= rows.right(), "the tile stays inside the transcript column: {tile:?} vs {rows:?}");
    }
    let first = tiles[0].origin.y;
    assert!(tiles[..3].iter().all(|tile| tile.origin.y == first), "the tiles that fit the width fill the first row: {tiles:?}");
    assert!(tiles[2].right() + px(8.) + tiles[3].size.width > rows.right(), "the row wraps only once its width is used up: {:?} vs {rows:?}", tiles[2]);
    assert!(tiles[3..].iter().all(|tile| tile.origin.y > first && tile.origin.y == tiles[3].origin.y), "the rest wraps to a second row: {tiles:?}");
    assert_eq!(tiles[3].left(), tiles[0].left(), "the second row starts at the message's left: {tiles:?}");
    let a = h.bounds("file-card-att-7");
    let b = h.bounds("file-card-att-8");
    let pa = h.bounds("file-panel-att-7");
    let pb = h.bounds("file-panel-att-8");
    for (card, panel) in [(&a, &pa), (&b, &pb)] {
        assert_eq!(panel, card, "the painted card fills its box: {panel:?} vs {card:?}");
        assert!(card.size.height >= px(56.) && card.size.height < px(200.), "a card is as tall as its content, not stretched: {card:?}");
        assert!(card.left() >= rows.left() && card.right() <= rows.right(), "the card stays inside the transcript column: {card:?} vs {rows:?}");
        assert!(card.top() >= tiles[5].bottom(), "the cards follow the pictures: {card:?} vs {:?}", tiles[5]);
    }
    assert!(b.left() >= a.right() || b.top() >= a.bottom(), "the cards do not overlap: {a:?} {b:?}");
    if a.origin.y == b.origin.y {
        assert_eq!(pa.size.height, pb.size.height, "cards in one row share the height of their painted panels: {pa:?} {pb:?}");
    }
    let files_bottom = tiles.iter().chain([&a, &b]).map(|part| part.bottom()).max().unwrap();
    let reply = h.text_bounds("Here are the timer").unwrap();
    assert!(reply.top() >= files_bottom, "the reply text starts below the whole files block, never over a card: {reply:?} vs {files_bottom:?}");
    let usage = h.text_bounds_all("5 out").pop().unwrap();
    assert!(usage.top() >= files_bottom, "the usage line starts below the whole files block: {usage:?} vs {files_bottom:?}");
}
