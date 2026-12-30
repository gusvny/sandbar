#[test]
fn a_context_frame_of_the_running_turn_moves_the_meter_and_adds_nothing_to_the_conversation() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    s.chat_mut("p").draft = "look again".into();
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::StreamMessage("s1".into(), "p".into(), "look again".into(), vec![])]);
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(s.chat("p").streaming);
    assert_eq!(s.chat("p").context, None, "the session measured nothing before this turn: the view had no figure to show");
    let rows = s.chat("p").items.len();

    let first = crate::context::Context { used_tokens: 60_183, window_tokens: 1_000_000, turns: 3, summarised_tokens: 0 };
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Context(first))).is_empty());
    assert_eq!(s.chat("p").context.map(|c| c.words()), Some("ctx 6% · 60.2k of 1M".into()), "the meter shows while the turn runs, from the model call that just ended");
    assert_eq!(s.chat("p").items.len(), rows, "a figure adds no row: {:?}", s.chat("p").items);
    assert!(s.chat("p").streaming && s.chat("p").turn.phase == Phase::Streaming, "the turn goes on");

    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("Found it.".into())));
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Context(crate::context::Context { used_tokens: 120_400, window_tokens: 1_000_000, turns: 4, summarised_tokens: 254_000 })));
    assert_eq!(s.chat("p").context.map(|c| c.words()), Some("ctx 12% · 120k of 1M · 254k summarised".into()), "each model call's figure replaces the one before it");

    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done", "context": {"used_tokens": 120400, "window_tokens": 1000000, "turns": 4, "summarised_tokens": 254000}}))));
    assert_eq!(s.chat("p").context.map(|c| c.percent()), Some(12), "the done payload carries the figure the stream ended on");
    assert_eq!(s.chat("p").items.len(), 2, "the person's message and the reply: {:?}", s.chat("p").items);
    assert!(!s.chat("p").streaming);
}
