fn parts_of(s: &AppState, key: &str) -> Vec<AssistantPart> {
    s.chat(key).items.iter().filter_map(|i| match i { ChatItem::Assistant { parts, .. } => Some(parts.clone()), _ => None }).next().unwrap_or_default()
}

fn sent(id: &str, name: &str, media_type: &str) -> crate::sent::SentFile {
    crate::sent::SentFile { id: id.into(), name: name.into(), media_type: media_type.into(), bytes: 7, note: Some("the lid".into()), path: format!("/d/{id}.bin") }
}

#[test]
fn attachment_events_join_into_one_files_part_after_the_call_and_its_files_are_kept_by_id() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::PickSession("p".into(), "s1".into()));
    reduce(&mut s, Msg::TurnStarted("s1".into()));
    reduce(&mut s, Msg::ChatEvent("s1".into(), StreamEvent::Tool { phase: "start".into(), name: "send".into(), summary: String::new(), description: None, arguments: None }));
    reduce(&mut s, Msg::ChatEvent("s1".into(), StreamEvent::Tool { phase: "end".into(), name: "send".into(), summary: "Sent to the chat: r.png.".into(), description: None, arguments: None }));
    reduce(&mut s, Msg::ChatEvent("s1".into(), StreamEvent::Attachment(sent("att-1", "r.png", "image/png"))));
    reduce(&mut s, Msg::ChatEvent("s1".into(), StreamEvent::Attachment(sent("att-2", "w.3mf", "model/3mf"))));
    reduce(&mut s, Msg::ChatEvent("s1".into(), StreamEvent::Tool { phase: "start".into(), name: "read".into(), summary: "x.rs".into(), description: None, arguments: None }));
    reduce(&mut s, Msg::ChatEvent("s1".into(), StreamEvent::Attachment(sent("att-3", "z.png", "image/png"))));
    reduce(&mut s, Msg::ChatEvent("s1".into(), StreamEvent::Tool { phase: "end".into(), name: "read".into(), summary: "10 lines".into(), description: None, arguments: None }));
    reduce(&mut s, Msg::ChatEvent("s1".into(), StreamEvent::Done(json!({"status": "done"}))));
    let shape: Vec<String> = parts_of(&s, "s1").iter().map(|p| match p { AssistantPart::Tool(t) => format!("t:{}", t.name), AssistantPart::Files(f) => format!("f:{}", f.iter().map(|f| f.id.as_str()).collect::<Vec<_>>().join(",")), other => format!("{other:?}").chars().take(8).collect() }).collect();
    assert_eq!(shape, vec!["t:send", "f:att-1,att-2", "t:read", "f:att-3"], "consecutive files share one part; a tool row between them starts another");
    assert_eq!(s.chat("s1").sent.len(), 3, "every file is known by id for the reload");
    let blank = ChatItem::Assistant { id: None, at: String::new(), status: Some("done".into()), usage: None, turns: None, live: false, meter: None, parts: vec![AssistantPart::Files(vec![sent("a", "n", "model/3mf")])] };
    assert!(!matches!(&blank, ChatItem::Assistant { parts, .. } if assistant_is_blank(parts)), "a message whose only content is files is not blank");
    assert_eq!(crate::pictures::referenced(&s.chat("s1")), std::collections::BTreeSet::from(["att-1".to_owned(), "att-3".to_owned()]), "the pictures among them are the ones the budget keeps");
}

#[test]
fn a_reload_puts_the_sent_files_under_their_message_from_the_sessions_rows() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let loaded: Session = serde_json::from_value(json!({
        "id": "s1", "project": "p", "role": "developer",
        "attachments": [
            {"id": "paste-1", "name": "paste.png", "media_type": "image/png", "bytes": 3},
            {"id": "att-1", "name": "r.png", "media_type": "image/png", "bytes": 7, "from": "assistant", "note": "the render", "path": "/d/att-1.png"},
            {"id": "att-2", "name": "w.3mf", "media_type": "model/3mf", "bytes": 7, "from": "assistant"}
        ],
        "messages": [
            {"id": 1, "at": "2026-01-02T08:00:00Z", "role": "user", "text": "show me", "attachments": ["paste-1"]},
            {"id": 2, "at": "2026-01-02T08:01:00Z", "role": "assistant", "status": "done", "text": "Here.", "attachments": ["att-1", "att-2", "att-9"], "tool_calls": [{"name": "send", "arguments": {}, "result": "Sent"}]},
            {"id": 3, "at": "2026-01-02T08:02:00Z", "role": "user", "text": "thanks"}
        ]
    })).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    let files: Vec<(String, String, Option<String>, String)> = assistant_files(&parts_of(&s, "s1")).map(|f| (f.id.clone(), f.name.clone(), f.note.clone(), f.path.clone())).collect();
    assert_eq!(files, vec![("att-1".to_owned(), "r.png".to_owned(), Some("the render".to_owned()), "/d/att-1.png".to_owned()), ("att-2".to_owned(), "w.3mf".to_owned(), None, String::new())], "an id without a row is skipped, and the files close the message");
    assert_eq!(s.chat("s1").attachments.sent_names.len(), 1, "the person's upload keeps its name for its bubble");
    let shape: Vec<String> = parts_of(&s, "s1").iter().map(|p| match p { AssistantPart::Files(_) => "f".to_owned(), _ => "x".to_owned() }).collect();
    assert_eq!(shape.last().unwrap(), "f", "{shape:?}");
}

#[test]
fn a_cards_actions_become_open_reveal_copy_and_save_effects_and_a_picture_opens_its_view() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    let fx = reduce(&mut s, Msg::OpenPath("/d/a.3mf".into()));
    assert_eq!(fx, vec![Effect::OpenExternal(crate::livehtml::Open::Path("/d/a.3mf".into()))]);
    let fx = reduce(&mut s, Msg::RevealPath("/d/a.3mf".into()));
    assert_eq!(fx, vec![Effect::OpenExternal(crate::livehtml::Open::Reveal("/d/a.3mf".into()))]);
    let fx = reduce(&mut s, Msg::SaveFileAs("/d/a.3mf".into(), "a.3mf".into()));
    assert_eq!(fx, vec![Effect::SaveFileAs("/d/a.3mf".into(), "a.3mf".into())]);
    let fx = reduce(&mut s, Msg::CopyPath("/d/a.3mf".into()));
    assert!(fx.is_empty(), "the copy is the window's, not an effect");

    reduce(&mut s, Msg::PickSession("p".into(), "s1".into()));
    let fx = reduce(&mut s, Msg::OpenPicture(PictureSource::Attachment { chat: "s1".into(), id: "att-1".into(), name: "r.png".into() }));
    assert_eq!(fx, vec![Effect::ReadPicture("s1".into(), "att-1".into())], "the view fetches the bytes through the session");
    assert_eq!(s.sheet, Some(Sheet::Picture { source: PictureSource::Attachment { chat: "s1".into(), id: "att-1".into(), name: "r.png".into() }, error: None }));
    let fx = reduce(&mut s, Msg::PictureRead("s1".into(), "att-1".into(), Err(ApiError::Bad("gone".into()))));
    assert!(fx.is_empty());
    assert_eq!(s.sheet, Some(Sheet::Picture { source: PictureSource::Attachment { chat: "s1".into(), id: "att-1".into(), name: "r.png".into() }, error: Some("gone".into()) }), "a picture that cannot be read says so in the view");
    let fx = reduce(&mut s, Msg::Escape);
    assert!(fx.is_empty() && s.sheet.is_none(), "Escape closes the view");

    let fx = reduce(&mut s, Msg::OpenPicture(PictureSource::File { project: "p".into(), repo: "app".into(), path: "docs/shot.png".into() }));
    assert_eq!(fx, vec![Effect::ReadFilePicture("p".into(), "app".into(), "docs/shot.png".into())]);
    assert_eq!(s.sheet.and_then(|s| match s { Sheet::Picture { source, .. } => Some(source.name().to_owned()), _ => None }).as_deref(), Some("shot.png"), "the view is named after the file");
}

#[test]
fn a_picture_in_the_files_tab_asks_for_its_bytes_once_the_text_is_refused() {
    let mut s = AppState::default();
    s.projects = vec![project("p")];
    s.selected = Some("p".into());
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::File { repo: "app".into(), path: "docs/shot.png".into() }));
    let fx = reduce(&mut s, Msg::FileLoaded("p".into(), "app".into(), "docs/shot.png".into(), Err(ApiError::Bad("file-binary".into()))));
    assert_eq!(fx, vec![Effect::ReadFilePicture("p".into(), "app".into(), "docs/shot.png".into())], "a picture's bytes are asked for beside its refused text");
    assert!(s.files.tabs[&CentreTab::File { repo: "app".into(), path: "docs/shot.png".into() }.key()].content.is_err());
    reduce(&mut s, Msg::OpenTab("p".into(), CentreTab::File { repo: "app".into(), path: "README.txt".into() }));
    let fx = reduce(&mut s, Msg::FileLoaded("p".into(), "app".into(), "README.txt".into(), Ok("text".into())));
    assert!(fx.is_empty(), "a text file asks for nothing more");
    assert_eq!(file_absolute("/w", &["app".to_owned()], "app", "docs/x.md").as_deref(), Some("/w/app/docs/x.md"));
    assert_eq!(file_absolute("/w/", &[], "", "README.md").as_deref(), Some("/w/README.md"));
    assert_eq!(file_absolute("/w", &["app".to_owned()], "other", "x.md"), None, "a repository the project does not declare has no known place");
}
