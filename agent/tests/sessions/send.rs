    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_send_tool_is_offered_and_its_files_stream_as_attachment_events_and_stay_in_the_transcript() {
        let (ws, store, s, _) = fake_turn_setup("sessions-send").await;
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(std::iter::repeat_n(7u8, 64));
        std::fs::write(ws.join("render.png"), &png).unwrap();
        std::fs::write(ws.join("Widget.3mf"), b"three-mf-bytes").unwrap();
        let first = format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"id": "chat-1", "choices": [{"delta": {"content": "Sending the render."}, "finish_reason": null}]}),
            json!({"choices": [{"delta": {"tool_calls": [{
                "index": 0, "id": "call-1",
                "function": {"name": "send", "arguments": "{\"paths\": [\"render.png\", \"Widget.3mf\", \"nope.txt\"], \"note\": \"the render\"}"}
            }]}, "finish_reason": "tool_calls"}]}),
        );
        let (url, _calls, bodies) = scripted_gateway_recording(vec![first, sse_text("Here is the render.", "stop") + "data: [DONE]\n\n"]).await;
        let gateway = Gateway::with_proxy(&url, &url);
        let turns = running().clone();
        let _r = turns.claim(&s.id, "demo").await.unwrap();
        let input = fake_input(&s, &ws, "show me the render", "clean");
        let tool = sandbar_ctl::send::tool(store.clone(), ws.join("data"), s.clone(), ws.clone());
        let events = Arc::new(StdMutex::new(Vec::new()));
        let seen = events.clone();
        let outcome = within_budget("the fake turn ends", run_turn(&store, &gateway, &turns, &info(&s), &ws, &input, vec![tool], move |ev| seen.lock().unwrap().push(ev))).await;
        assert_eq!(outcome.status, "done", "{:?}", outcome.error);
        let bodies = bodies.lock().unwrap();
        let offered: Vec<&str> = bodies[0]["tools"].as_array().unwrap().iter().map(|t| t["function"]["name"].as_str().unwrap_or("")).collect();
        assert!(offered.contains(&"send"), "the model is offered the send tool: {offered:?}");
        let send_description = bodies[0]["tools"].as_array().unwrap().iter().find(|t| t["function"]["name"] == "send").map(|t| t["function"]["description"].as_str().unwrap_or("")).unwrap_or("");
        assert!(send_description.contains("Use it on your own initiative") && send_description.contains("in that same turn rather than only naming its path"), "the send tool offered to the model says to send on its own initiative: {send_description}");

        let events = events.lock().unwrap();
        let end_at = events.iter().position(|e| matches!(e, StreamEvent::Tool { phase, name, .. } if phase == "end" && name == "send")).expect("the send call's end");
        let attachments: Vec<(String, String, String, i64, Option<String>, String)> = events.iter().filter_map(|e| match e {
            StreamEvent::Attachment { id, name, media_type, size, note, path } => Some((id.clone(), name.clone(), media_type.clone(), *size, note.clone(), path.clone())),
            _ => None,
        }).collect();
        assert_eq!(attachments.len(), 2, "a shown file is an event, a refused one is not: {events:?}");
        assert!(end_at < events.iter().position(|e| matches!(e, StreamEvent::Attachment { .. })).unwrap(), "the files follow the call's end");
        assert_eq!((attachments[0].1.as_str(), attachments[0].2.as_str(), attachments[0].3, attachments[0].4.as_deref()), ("render.png", "image/png", 72, Some("the render")));
        assert_eq!((attachments[1].1.as_str(), attachments[1].2.as_str(), attachments[1].3, attachments[1].4.as_deref()), ("Widget.3mf", "model/3mf", 14, Some("the render")));
        assert!(attachments[0].5.ends_with(&format!("{}.png", attachments[0].0)) && attachments[1].5.ends_with(&format!("{}.3mf", attachments[1].0)), "{}", attachments[1].5);
        let frame = StreamEvent::Attachment { id: "a".into(), name: "n.png".into(), media_type: "image/png".into(), size: 7, note: None, path: "/p/a.png".into() }.frame();
        assert_eq!(frame, "event: attachment\ndata: {\"id\":\"a\",\"name\":\"n.png\",\"media_type\":\"image/png\",\"size\":7,\"note\":null,\"path\":\"/p/a.png\"}\n\n");
        drop(events);
        turns.release(&s.id).await;

        let rows = session_messages_read(&store, &store.session(&s.id).unwrap().unwrap()).await.unwrap();
        let call_row = rows.iter().find(|r| r.tool_calls.as_ref().and_then(Value::as_array).is_some_and(|c| c.iter().any(|c| c["name"] == "send"))).expect("the call's row").clone();
        let calls = call_row.tool_calls.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
        assert_eq!(call_row.attachments, Some(vec![attachments[0].0.clone(), attachments[1].0.clone()]), "a reloaded chat finds the files under the message that sent them: {call_row:?}");
        assert!(calls[0]["result"].as_str().unwrap_or("").starts_with("Sent to the chat: render.png (image/png, 72 B); Widget.3mf (model/3mf, 14 B)."), "{}", calls[0]["result"]);
        assert!(calls[0]["result"].as_str().unwrap_or("").contains("Not sent: nope.txt: does not exist"));
        let stored = store.session_attachments(&s.id).unwrap();
        assert_eq!(stored.len(), 2);
        assert!(stored.iter().all(|a| a.from == sandbar_ctl::attachments::ASSISTANT && a.note.as_deref() == Some("the render")));
        let mut stored_ids = stored.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        stored_ids.sort();
        let mut sent_ids = vec![attachments[0].0.clone(), attachments[1].0.clone()];
        sent_ids.sort();
        assert_eq!(stored_ids, sent_ids, "the rows are the two shown files (the store orders same-millisecond rows by id)");
        let _ = std::fs::remove_dir_all(ws);
    }
