#[derive(Default)]
struct HeldRows {
    revision: u64,
    next_id: u64,
    rows: Vec<Queued>,
}

impl HeldRows {
    fn view(&self) -> QueueView {
        QueueView { queue: self.rows.clone(), revision: self.revision }
    }

    fn hold(&mut self, text: &str) -> QueueView {
        self.hold_with(text, Vec::new())
    }

    fn hold_with(&mut self, text: &str, attachments: Vec<String>) -> QueueView {
        self.next_id += 1;
        self.revision += 1;
        self.rows.push(Queued { id: self.next_id, text: text.to_owned(), attachments, queued_at: String::new() });
        self.view()
    }

    fn take(&mut self, id: u64) -> bool {
        let before = self.rows.len();
        self.rows.retain(|q| q.id != id);
        let gone = self.rows.len() != before;
        if gone {
            self.revision += 1;
        }
        gone
    }

    fn texts(&self) -> Vec<&str> {
        self.rows.iter().map(|q| q.text.as_str()).collect()
    }
}

type Held = BTreeMap<String, HeldRows>;

fn settle(s: &mut AppState, held: &mut Held, mut fx: Vec<Effect>) -> Vec<Effect> {
    let mut out = Vec::new();
    for _ in 0..64 {
        let mut next = Vec::new();
        for effect in fx.drain(..) {
            match effect {
                Effect::Queue(sid, _, change) => {
                    let rows = held.entry(sid.clone()).or_default();
                    let view = match &change {
                        QueueChange::Hold { text, attachments } => rows.hold_with(text, attachments.clone()),
                        QueueChange::Edit { id, text } => {
                            rows.revision += 1;
                            if let Some(row) = rows.rows.iter_mut().find(|q| q.id == *id) {
                                row.text = text.clone();
                            }
                            rows.view()
                        }
                        QueueChange::Delete(id) => {
                            rows.take(*id);
                            rows.view()
                        }
                        QueueChange::Order(ids) => {
                            let before = std::mem::take(&mut rows.rows);
                            rows.rows = ids.iter().filter_map(|id| before.iter().find(|q| q.id == *id).cloned()).collect();
                            rows.revision += 1;
                            rows.view()
                        }
                        QueueChange::Discard => {
                            rows.rows.clear();
                            rows.revision += 1;
                            rows.view()
                        }
                    };
                    next.extend(reduce(s, Msg::QueueChanged(sid, Box::new(change), Ok(view))));
                }
                Effect::QueueLoad(sid) => {
                    let view = held.entry(sid.clone()).or_default().view();
                    next.extend(reduce(s, Msg::QueueLoaded(sid, Ok(view))));
                }
                other => out.push(other),
            }
        }
        if next.is_empty() {
            return out;
        }
        fx = next;
    }
    panic!("the queue never settled");
}

fn step(s: &mut AppState, held: &mut Held, msg: Msg) -> Vec<Effect> {
    let fx = reduce(s, msg);
    settle(s, held, fx)
}

fn posted(s: &mut AppState, held: &mut Held, fx: Vec<Effect>) -> Vec<Effect> {
    let mut out = Vec::new();
    for effect in fx {
        match effect {
            Effect::QueueSend(sid, _, id) => {
                assert!(held.entry(sid.clone()).or_default().take(id), "the session holds the row the window posts, until the turn takes it");
                out.extend(reduce(s, Msg::QueueSent(sid, id, Ok(QueuedReply::Steered))));
            }
            other => out.push(other),
        }
    }
    settle(s, held, out)
}

fn queued(s: &mut AppState, held: &mut Held, msg: Msg) -> Vec<Effect> {
    let fx = step(s, held, msg);
    posted(s, held, fx)
}

fn steering() -> (AppState, Held) {
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::TurnStarted("p".into()));
    (s, Held::new())
}

fn tray(s: &AppState) -> Vec<String> {
    s.chat("p").queue.iter().map(|q| q.text.clone()).collect()
}

fn shown(id: &str, busy: bool, messages: Vec<Value>, view: &QueueView) -> Session {
    serde_json::from_value(json!({ "id": id, "project": "p", "busy": busy, "messages": messages, "queue": view.queue, "queue_revision": view.revision })).unwrap()
}

fn outbox(s: &AppState) -> Vec<String> {
    s.chat("p").queue_outbox.iter().map(|r| r.text.clone()).collect()
}

fn chip(s: &mut AppState) {
    s.chat_mut("p").attachments.sent_names.insert("p1".into(), ("paste-1.png".into(), 120));
    s.chat_mut("p").attachments.items.push(crate::attach::Attachment::Ready { id: "p1".into(), name: "paste-1.png".into(), media_type: "image/png".into(), bytes: 120 });
}

#[test]
fn two_messages_queued_during_a_turn_survive_a_reload_and_the_second_goes_out_in_its_turn() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "first".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the first is posted; the window is gone before the session answers");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn took it all the same: the session's queue no longer holds it");
    s.chat_mut("p").draft = "second".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty());
    assert_eq!(held["s1"].texts(), vec!["second"], "the second was never sent from the first window: the session holds it all the same");

    let mut fresh = AppState::default();
    fresh.open_chat("p", "s1");
    let view = held["s1"].view();
    let reloaded = shown("s1", true, vec![json!({"id": 1, "at": "t1", "role": "user", "text": "first", "status": "steered"})], &view);
    assert_eq!(reduce(&mut fresh, Msg::SessionLoaded(Ok(reloaded))), vec![Effect::QueueSend("s1".into(), "p".into(), 2)], "a window with no memory of the turn finds the second still queued and posts it into the turn that runs");
    assert_eq!(tray(&fresh), vec!["second".to_owned()]);
    assert!(!fresh.chat("p").queue_prompt, "a turn runs: the row goes out, nobody is asked");
    assert!(posted(&mut fresh, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 2)]).is_empty());
    assert_eq!(held["s1"].texts(), Vec::<&str>::new());
    reduce(&mut fresh, Msg::ChatEvent("p".into(), StreamEvent::Steered("second".into())));
    reduce(&mut fresh, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"}))));
    let items = fresh.chat("p").items;
    assert_eq!(items.iter().filter(|i| matches!(i, ChatItem::User { text, steered: true, .. } if text == "second")).count(), 1, "the transcript gains the message exactly once: {items:?}");
    assert!(fresh.chat("p").queue.is_empty() && !fresh.chat("p").queue_prompt);
}

#[test]
fn a_window_opened_after_the_turn_ended_raises_the_prompt_from_the_session_s_state() {
    let mut held = Held::new();
    let view = held.entry("s1".to_owned()).or_default().hold("still yours");
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    assert!(reduce(&mut s, Msg::SessionLoaded(Ok(shown("s1", false, vec![], &view)))).is_empty(), "no turn runs: the row is not posted by itself");
    assert_eq!(tray(&s), vec!["still yours".to_owned()]);
    assert!(s.chat("p").queue_prompt, "nothing in this window remembers a turn: the session says a message waits and no turn runs");
    assert_eq!(reduce(&mut s, Msg::QueueSendRemaining("p".into())), vec![Effect::QueueStart("s1".into(), "p".into(), 1)], "so the person may send it as a new turn");
    assert!(matches!(s.chat("p").items.last(), Some(ChatItem::User { text, steered: false, .. }) if text == "still yours"), "it stands at once as the person's message");
    assert!(!s.chat("p").queue_prompt && s.chat("p").turn.is_running());
    assert!(reduce(&mut s, Msg::QueueTaken("s1".into(), 1)).is_empty());
    assert!(s.chat("p").queue.is_empty() && s.chat("p").queue_in_flight.is_none());
}

#[test]
fn a_row_the_session_will_not_hold_goes_back_to_the_composer_with_its_image_and_the_reason() {
    let (mut s, _held) = steering();
    chip(&mut s);
    s.chat_mut("p").draft = "what is this?".into();
    let hold = QueueChange::Hold { text: "what is this?".into(), attachments: vec!["p1".into()] };
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::Queue("s1".into(), "p".into(), hold.clone())]);
    assert_eq!(s.chat("p").draft, "");
    assert!(s.chat("p").attachments.items.is_empty(), "the chips go with the message");
    assert_eq!(outbox(&s), vec!["what is this?"], "the window keeps the row only until the session acknowledges the hold");
    let refused = crate::api::ApiError::Refused { status: 400, code: "model-cannot-see-images".into(), message: "this model cannot see images; switch the session to glm-5.4 or send text".into() };
    assert!(reduce(&mut s, Msg::QueueChanged("s1".into(), Box::new(hold), Err(refused))).is_empty());
    let c = s.chat("p");
    assert_eq!(c.draft, "what is this?", "the person's words are theirs again");
    assert!(matches!(c.attachments.items.as_slice(), [crate::attach::Attachment::Ready { id, .. }] if id == "p1"), "and so is the image: {:?}", c.attachments.items);
    assert!(c.attachments.needs_vision.is_some(), "the composer says why and offers the switch");
    assert!(c.queue.is_empty() && c.queue_outbox.is_empty(), "nothing waits: the session did not take it");
}

#[test]
fn a_change_the_session_refuses_is_undone_from_the_tray_and_said() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the head is posted; the session has not answered yet");
    s.chat_mut("p").draft = "two".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the second waits behind it");
    step(&mut s, &mut held, Msg::QueueBeginEdit("p".into(), 2));
    let edit = QueueChange::Edit { id: 2, text: "two, edited".into() };
    assert_eq!(reduce(&mut s, Msg::QueueSaveEdit("p".into(), "two, edited".into())), vec![Effect::Queue("s1".into(), "p".into(), edit.clone())]);
    assert_eq!(tray(&s), vec!["one", "two, edited"], "the tray changes at once");
    let fx = reduce(&mut s, Msg::QueueChanged("s1".into(), Box::new(edit), Err(crate::api::ApiError::Unreachable("no route".into()))));
    assert_eq!(fx, vec![Effect::QueueLoad("s1".into())], "the window asks for the session's queue again");
    assert_eq!(s.chat("p").hint.as_deref(), Some("no route"));
    assert!(settle(&mut s, &mut held, fx).is_empty());
    assert_eq!(tray(&s), vec!["one", "two"], "the tray is the session's, not the window's wish");
}

#[test]
fn a_row_another_window_took_back_leaves_the_tray_and_an_older_view_does_not_bring_it_back() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the head is posted; the session has not answered yet");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn has it; the window has not heard");
    s.chat_mut("p").draft = "two".into();
    step(&mut s, &mut held, Msg::SendDraft("p".into()));
    assert_eq!(tray(&s), vec!["one", "two"]);
    assert_eq!(held["s1"].revision, 3);
    assert!(held.get_mut("s1").unwrap().take(2));
    assert!(step(&mut s, &mut held, Msg::QueueSelect("p".into(), 2)).is_empty());
    assert!(reduce(&mut s, Msg::QueueLoaded("s1".into(), Ok(held["s1"].view()))).is_empty());
    assert_eq!(tray(&s), vec!["one"], "the row another window took back is gone from the tray; the posted one stays, a turn is taking it");
    assert!(step(&mut s, &mut held, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))).is_empty(), "the answer for the posted one takes it out; nothing waits");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("one".into()))).is_empty());
    assert!(s.chat("p").queue.is_empty() && s.chat("p").queue_in_flight.is_none());
    let older = QueueView { queue: vec![Queued { id: 2, text: "two".into(), attachments: vec![], queued_at: String::new() }], revision: 1 };
    assert!(reduce(&mut s, Msg::QueueLoaded("s1".into(), Ok(older))).is_empty());
    assert!(s.chat("p").queue.is_empty(), "a view older than the one the window took is not applied over it");
}

#[test]
fn a_row_another_window_posted_first_is_dropped_from_the_tray_and_the_next_one_goes_out() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the head is posted; the session has not answered yet");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn has it; the window has not heard");
    for text in ["two", "three"] {
        s.chat_mut("p").draft = text.into();
        assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "each waits behind the posted head");
    }
    assert_eq!(tray(&s), vec!["one", "two", "three"]);
    assert_eq!(
        step(&mut s, &mut held, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))),
        vec![Effect::QueueSend("s1".into(), "p".into(), 2)],
        "the answer for the first takes it out of the tray, and the second is posted"
    );
    assert_eq!(s.chat("p").queue_in_flight, Some(2));
    assert_eq!(tray(&s), vec!["two", "three"], "on its way, briefly: the server has not answered yet");
    let gone = QueueView { queue: vec![Queued { id: 3, text: "three".into(), attachments: vec![], queued_at: String::new() }], revision: 9 };
    let fx = reduce(&mut s, Msg::QueueSent("s1".into(), 2, Ok(QueuedReply::Gone(Box::new(gone)))));
    assert_eq!(fx, vec![Effect::QueueSend("s1".into(), "p".into(), 3)], "the row is gone from the session: another window posted it first; the window drops it and posts the next head");
    assert_eq!(tray(&s), vec!["three"]);
    assert!(!s.chat("p").queue_refused && s.chat("p").hint.is_none(), "another window's doing is not a refusal here");
}

#[test]
fn a_row_sent_as_a_new_turn_that_finds_a_turn_running_is_steered_like_any_message() {
    let mut held = Held::new();
    let view = held.entry("s1".to_owned()).or_default().hold("too late");
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(shown("s1", false, vec![], &view))));
    assert_eq!(reduce(&mut s, Msg::QueueSendRemaining("p".into())), vec![Effect::QueueStart("s1".into(), "p".into(), 1)]);
    assert!(s.chat("p").turn.phase == Phase::Streaming, "the head opens a turn of its own");
    assert!(reduce(&mut s, Msg::TurnStarted("s1".into())).is_empty(), "the request begins: nothing behind the head is posted while it is on its way");
    assert!(s.chat("p").turn.attached);
    assert!(reduce(&mut s, Msg::QueueSteered("s1".into(), 1)).is_empty(), "nothing waits behind it");
    let c = s.chat("p");
    assert!(matches!(c.items.as_slice(), [ChatItem::User { text, steered: true, .. }] if text == "too late"), "the optimistic turn's block goes; the message stands marked steered: {:?}", c.items);
    assert!(!c.turn.attached && c.turn.is_running(), "the turn is someone else's stream: this window has none to wait for");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none() && !c.queue_prompt, "the turn has it: nothing waits");
    assert!(c.turn_error.is_none(), "a steer is not a failure");
}

#[test]
fn a_row_sent_as_a_new_turn_that_the_session_refuses_stays_held_under_the_error() {
    let mut held = Held::new();
    let view = held.entry("s1".to_owned()).or_default().hold("try again");
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    reduce(&mut s, Msg::SessionLoaded(Ok(shown("s1", false, vec![], &view))));
    assert_eq!(reduce(&mut s, Msg::QueueSendRemaining("p".into())), vec![Effect::QueueStart("s1".into(), "p".into(), 1)]);
    let refused = crate::api::ApiError::Refused { status: 409, code: "session-busy".into(), message: "a turn of session s1 is already running".into() };
    let fx = reduce(&mut s, Msg::StreamFailed("s1".into(), refused));
    assert_eq!(fx, vec![Effect::LoadSession("s1".into())], "what became of the posted row is the session's to say");
    let c = s.chat("p");
    assert!(c.turn_error.as_deref().is_some_and(|e| e.contains("session-busy")), "the refusal is the turn's error row");
    assert_eq!(tray(&s), vec!["try again".to_owned()], "the session still holds the row: it is not lost");
    assert!(c.queue_prompt, "no turn runs: the person is asked what to do with it");
}

#[test]
fn a_held_image_the_model_cannot_see_comes_back_to_the_composer_and_leaves_the_session_s_queue() {
    let mut held = Held::new();
    let rows = held.entry("s1".to_owned()).or_default();
    rows.next_id = 1;
    rows.revision = 1;
    rows.rows.push(Queued { id: 1, text: "look".into(), attachments: vec!["p1".into()], queued_at: String::new() });
    let view = rows.view();
    let mut s = AppState::default();
    s.open_chat("p", "s1");
    chip(&mut s);
    reduce(&mut s, Msg::SessionLoaded(Ok(shown("s1", false, vec![], &view))));
    assert_eq!(reduce(&mut s, Msg::QueueSendRemaining("p".into())), vec![Effect::QueueStart("s1".into(), "p".into(), 1)]);
    assert!(s.chat("p").items.iter().any(|i| matches!(i, ChatItem::User { text, .. } if text == "look")));
    let fx = reduce(&mut s, Msg::QueueNeedsVision("s1".into(), 1, "model-cannot-see-images".into(), "this model cannot see images".into()));
    assert_eq!(fx, vec![Effect::Queue("s1".into(), "p".into(), QueueChange::Delete(1))], "its words are the person's again in the composer: the session need not hold them");
    let c = s.chat("p");
    assert_eq!(c.draft, "look");
    assert!(c.attachments.needs_vision.is_some() && !c.attachments.items.is_empty(), "the chip and the offer to switch are back");
    assert!(c.items.is_empty() && !c.streaming && !c.turn.is_running(), "no optimistic turn is left behind: {:?}", c.items);
    assert!(tray(&s).is_empty() && !c.queue_prompt);
    assert!(settle(&mut s, &mut held, fx).is_empty());
    assert!(held["s1"].rows.is_empty());
}

#[test]
fn rows_typed_faster_than_the_session_answers_are_shown_at_once_and_held_in_order() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "one".into();
    let first = QueueChange::Hold { text: "one".into(), attachments: vec![] };
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::Queue("s1".into(), "p".into(), first.clone())]);
    s.chat_mut("p").draft = "two".into();
    assert!(reduce(&mut s, Msg::SendDraft("p".into())).is_empty(), "one change is on its way at a time: the second waits its turn");
    assert_eq!(outbox(&s), vec!["one", "two"], "both are shown while the session has neither");
    assert!(tray(&s).is_empty());
    let view = held.entry("s1".to_owned()).or_default().hold("one");
    let fx = reduce(&mut s, Msg::QueueChanged("s1".into(), Box::new(first), Ok(view)));
    let second = QueueChange::Hold { text: "two".into(), attachments: vec![] };
    assert_eq!(fx, vec![Effect::Queue("s1".into(), "p".into(), second.clone()), Effect::QueueSend("s1".into(), "p".into(), 1)], "the row behind goes to the session now, in order, and the held head is posted at once");
    assert_eq!(outbox(&s), vec!["two"]);
    assert_eq!(tray(&s), vec!["one"]);
    assert_eq!(settle(&mut s, &mut held, fx), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert!(outbox(&s).is_empty());
    assert_eq!(tray(&s), vec!["one", "two"]);
    assert_eq!(held["s1"].texts(), vec!["one", "two"], "typed in that order, held in that order");
}

#[test]
fn clear_all_takes_the_rows_on_their_way_to_the_session_back_too() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)], "the head is posted; the session has not answered yet");
    s.chat_mut("p").draft = "two".into();
    let hold = QueueChange::Hold { text: "two".into(), attachments: vec![] };
    assert_eq!(reduce(&mut s, Msg::SendDraft("p".into())), vec![Effect::Queue("s1".into(), "p".into(), hold.clone())]);
    s.chat_mut("p").draft = "three".into();
    reduce(&mut s, Msg::SendDraft("p".into()));
    let fx = reduce(&mut s, Msg::QueueClear("p".into()));
    assert!(fx.is_empty(), "a change is already on its way: the discard waits behind it: {fx:?}");
    assert_eq!(tray(&s), vec!["one"], "the row the turn is taking stays; it is the agent's");
    assert_eq!(outbox(&s), vec!["two"], "the row already on its way to the session cannot be un-sent; it is discarded there");
    let view = held.entry("s1".to_owned()).or_default().hold("two");
    let fx = reduce(&mut s, Msg::QueueChanged("s1".into(), Box::new(hold), Ok(view)));
    assert_eq!(fx, vec![Effect::Queue("s1".into(), "p".into(), QueueChange::Discard)], "the rows the session did take are discarded there");
    assert!(settle(&mut s, &mut held, fx).is_empty());
    assert!(held["s1"].rows.is_empty() && tray(&s) == vec!["one"] && outbox(&s).is_empty(), "the session holds nothing, the window shows only the posted row");
}

fn window(id: &str, busy: bool, older: usize, messages: Vec<Value>, view: &QueueView) -> Session {
    serde_json::from_value(json!({ "id": id, "project": "p", "busy": busy, "older_count": older, "messages": messages, "queue": view.queue, "queue_revision": view.revision })).unwrap()
}

fn said(id: i64, role: &str, text: &str, status: &str) -> Value {
    json!({"id": id, "at": "t1", "role": role, "text": text, "status": status})
}

#[test]
fn a_reload_whose_page_slid_still_finds_the_posted_row_in_the_transcript() {
    let (mut s, mut held) = steering();
    let first: Vec<Value> = (1..=1000).map(|id| said(id, "assistant", "earlier", "done")).collect();
    reduce(&mut s, Msg::SessionLoaded(Ok(window("s1", true, 0, first, &QueueView::default()))));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    assert!(s.chat("p").turn.attached, "this window reads the turn's stream");
    s.chat_mut("p").draft = "go left".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert!(held.get_mut("s1").unwrap().take(1), "the turn took it; the answer has not reached this window: only a read of the session can tell it");
    assert_eq!(s.chat("p").queue_in_flight, Some(1));

    let mut slid: Vec<Value> = (4..=1005).map(|id| said(id, "assistant", "later", "done")).collect();
    slid[1002 - 4] = said(1002, "user", "go left", "steered");
    reduce(&mut s, Msg::SessionLoaded(Ok(window("s1", true, 3, slid, &held["s1"].view()))));
    let c = s.chat("p");
    assert!(c.queue.is_empty() && c.queue_in_flight.is_none(), "three rows slid out of the page and the steered row sits in the middle of what is new: the read still finds it, and the session's queue no longer holds it: {:?}", c.queue);
    assert!(c.items.iter().any(|i| matches!(i, ChatItem::User { id: Some(1002), steered: true, .. })), "the transcript shows it once, where the server has it: {} items", c.items.len());
}

#[test]
fn a_frame_for_a_row_a_read_of_the_session_placed_in_the_transcript_leaves_the_row_that_read_posted_alone() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let running: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(running)));
    reduce(&mut s, Msg::TurnStarted("p".into()));
    s.chat_mut("p").draft = "go left".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    s.chat_mut("p").draft = "and this".into();
    assert!(step(&mut s, &mut held, Msg::SendDraft("p".into())).is_empty(), "the second waits behind the posted head");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn took the first; the window switched away and back before its frame arrived");
    let grown = shown("s1", true, vec![json!({"id": 1, "at": "t1", "role": "user", "text": "go left", "status": "steered"})], &held["s1"].view());
    assert_eq!(
        reduce(&mut s, Msg::SessionLoaded(Ok(grown))),
        vec![Effect::QueueSend("s1".into(), "p".into(), 2)],
        "the read places the first in the transcript and takes it out of the tray; the second goes out"
    );
    assert_eq!(tray(&s), vec!["and this"]);
    assert_eq!(s.chat("p").queue_in_flight, Some(2));
    assert!(!s.chat("p").turn.attached, "the read found the turn running: as far as the turn's state says, no stream is this window's");
    reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Text("working".into())));
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Steered("go left".into()))).is_empty(), "the stream this window opened is still delivering: the frame for the first arrives while the second is on its way");
    let c = s.chat("p");
    assert_eq!(tray(&s), vec!["and this"], "and it takes nothing: the second is still the row on its way, not taken by a frame that was not its: {:?}", c.queue);
    assert_eq!(c.queue_in_flight, Some(2));
    assert_eq!(c.items.iter().filter(|i| matches!(i, ChatItem::User { text, .. } if text == "go left")).count(), 1, "the first stands once, where the transcript has it: {:?}", c.items);
    assert!(c.items.iter().filter(|i| matches!(i, ChatItem::User { text, steered: true, .. } if text == "and this")).count() == 0, "and the second is not marked steered before the server says so");
    assert_eq!(posted(&mut s, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 2)]), Vec::<Effect>::new(), "nothing waits behind the second");
    assert!(s.chat("p").queue.is_empty() && s.chat("p").queue_in_flight.is_none());
}

#[test]
fn frames_the_answers_owed_are_forgotten_once_the_turn_is_over() {
    let (mut s, mut held) = steering();
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert_eq!(posted(&mut s, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 1)]), Vec::<Effect>::new());
    assert_eq!(s.chat("p").queue_owed, vec!["one".to_owned()], "the stream has not said `steered` for it yet");
    assert!(reduce(&mut s, Msg::ChatEvent("p".into(), StreamEvent::Done(json!({"status": "done"})))).is_empty());
    assert!(s.chat("p").queue_owed.is_empty(), "the turn is over: no frame of it is owed any more");

    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let running: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(running)));
    s.chat_mut("p").draft = "go left".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    assert!(held.get_mut("s1").unwrap().take(1));
    assert!(step(&mut s, &mut held, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))).is_empty());
    assert_eq!(s.chat("p").queue_owed, vec!["go left".to_owned()], "no stream of this turn is the window's, but a late frame of one it opened earlier cannot be ruled out: the frame is owed until the turn is over");
    let over = shown("s1", false, vec![json!({"id": 1, "at": "t1", "role": "user", "text": "go left", "status": "steered"})], &held["s1"].view());
    assert!(reduce(&mut s, Msg::SessionLoaded(Ok(over))).is_empty());
    assert!(s.chat("p").queue_owed.is_empty(), "a read that finds the turn over owes no frame");
}

#[test]
fn a_steered_answer_is_followed_by_a_read_of_the_session_s_queue_so_a_row_another_window_held_reaches_the_tray() {
    let mut s = AppState::default();
    s.chat_mut("p").session_id = Some("s1".into());
    let mut held = Held::new();
    let loaded: Session = serde_json::from_value(json!({"id": "s1", "project": "p", "busy": true})).unwrap();
    reduce(&mut s, Msg::SessionLoaded(Ok(loaded)));
    s.chat_mut("p").draft = "one".into();
    assert_eq!(step(&mut s, &mut held, Msg::SendDraft("p".into())), vec![Effect::QueueSend("s1".into(), "p".into(), 1)]);
    held.entry("s1".to_owned()).or_default().hold("two");
    assert_eq!(tray(&s), vec!["one"], "another window held a row meanwhile: this one has not heard, and shows the session's queue as it last read it");
    assert!(held.get_mut("s1").unwrap().take(1), "the turn takes the first");
    assert_eq!(
        reduce(&mut s, Msg::QueueSent("s1".into(), 1, Ok(QueuedReply::Steered))),
        vec![Effect::QueueLoad("s1".into())],
        "the answer takes the first out, and the window reads the session's queue again: the tray is about to change, and another window may have changed it too"
    );
    assert_eq!(settle(&mut s, &mut held, vec![Effect::QueueLoad("s1".into())]), vec![Effect::QueueSend("s1".into(), "p".into(), 2)], "the row the other window held is the tray's now, and goes out, top first");
    assert_eq!(tray(&s), vec!["two"], "the tray is the session's queue: one row, the one it holds, on its way");
    assert_eq!(s.chat("p").queue_in_flight, Some(2));
    assert!(posted(&mut s, &mut held, vec![Effect::QueueSend("s1".into(), "p".into(), 2)]).is_empty());
    assert!(s.chat("p").queue.is_empty() && s.chat("p").queue_in_flight.is_none(), "and once the server answers, that one leaves too: the session holds nothing, and neither does the tray");
}
