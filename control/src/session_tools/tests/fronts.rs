use super::*;
use super::cancels::a_cancel_state;

fn slot_row(f: &BotFixture, id: &str) -> crate::store::ActivityRow {
    f.store.activities_of(id).unwrap().into_iter().rev().find(|a| a.kind == "slot").unwrap()
}

#[tokio::test]
async fn a_bot_moves_its_own_queued_task_to_the_front_from_its_session_the_way_the_front_route_does() {
    let f = bot_fixture("session-tools-bot-front");
    let state = a_cancel_state(&f, Arc::new(cancels::ATemporal::default())).await;
    assert_eq!(f.store.round_slot("261205-ownT", "demo", "nightwatch", 1, 1).unwrap().place, 1, "one round of the bot runs: the first asker waits");
    assert_eq!(f.store.round_slot("261205-lndT", "demo", "nightwatch", 1, 1).unwrap().place, 2);
    let ctx = BotActionToolContext::control(state.clone(), f.nightwatch.clone(), RoundStarter::Itself);

    let v = ctx.run(&BotActionArgs::Front { task: "261205-lndT".into() }).await.unwrap();
    assert_eq!((v["action"].as_str(), v["task"].as_str(), v["by"].as_str(), v["fronted_by"].as_str()), (Some("front"), Some("261205-lndT"), Some("nightwatch"), Some("nightwatch")), "{v}");
    assert!(v["line_error"].is_null(), "{v}");
    let line = v["recorded"].as_str().unwrap();
    assert!(line.starts_with("nightwatch moved 261205-lndT to the front of its queue, past 1 task, ") && ends_with_clock(line), "{line}");
    assert_eq!(v["view"]["state"], "queued", "{}", v["view"]);
    assert_eq!(v["view"]["slot"]["place"], 1, "{}", v["view"]);
    assert_eq!(v["view"]["slot"]["fronted"]["by"], "nightwatch", "the task view says who moved it: {}", v["view"]["slot"]);
    assert_eq!(v["view"]["front"]["passed"], json!(["261205-ownT"]));
    let moved = slot_row(&f, "261205-lndT");
    assert_eq!(moved.result.as_ref().unwrap()["front"].as_array().unwrap().len(), 1, "{moved:?}");
    assert_eq!((moved.result.as_ref().unwrap()["front"][0]["by"].as_str(), moved.result.as_ref().unwrap()["front"][0]["from"].as_i64()), (Some("nightwatch"), Some(2)), "the slot row records the move and the bot as its actor: {moved:?}");
    assert_eq!(f.store.open_slot_reason("261205-lndT").unwrap().unwrap().rsplit(" · ").next(), Some("1st in line"));
    assert_eq!(f.store.open_slot_reason("261205-ownT").unwrap().unwrap().rsplit(" · ").next(), Some("2nd in line"), "the one it passed has its line written again");
    assert_eq!(slot_row(&f, "261205-ownT").result.as_ref().unwrap()["front"], Value::Null, "and no move of its own");

    let again = ctx.run(&BotActionArgs::Front { task: "261205-lndT".into() }).await.unwrap();
    assert!(again["recorded"].as_str().unwrap().starts_with("nightwatch moved 261205-lndT to the front of its queue: it is first in line, "), "{}", again);
    assert_eq!(slot_row(&f, "261205-lndT").result.as_ref().unwrap()["front"].as_array().unwrap().len(), 2, "a second move is recorded too");

    let polled = f.store.round_slot("261205-lndT", "demo", "nightwatch", 1, 1).unwrap();
    assert!(!polled.started && polled.place == 1, "the next poll keeps the moved task first: {polled:?}");
    assert_eq!(f.store.round_slot("261205-ownT", "demo", "nightwatch", 1, 1).unwrap().place, 2, "and the one it passed behind it");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_front_is_refused_by_name_for_what_is_not_this_bots_queued_task_and_a_refusal_writes_nothing() {
    let f = bot_fixture("session-tools-bot-front-refusals");
    let state = a_cancel_state(&f, Arc::new(cancels::ATemporal::default())).await;
    assert_eq!(f.store.round_slot("261205-ownT", "demo", "nightwatch", 1, 1).unwrap().place, 1);
    let ctx = BotActionToolContext::control(state.clone(), f.nightwatch.clone(), RoundStarter::Itself);
    let refused = |r: ApiFault, status: axum::http::StatusCode, code: &str, says: &[&str]| {
        assert_eq!((r.status, r.code), (status, code), "{}", r.message);
        for s in says {
            assert!(r.message.contains(s), "{} does not say {s:?}", r.message);
        }
    };
    let forbidden = axum::http::StatusCode::FORBIDDEN;
    let conflict = axum::http::StatusCode::CONFLICT;
    refused(ctx.run(&BotActionArgs::Front { task: "261205-othR".into() }).await.unwrap_err(), forbidden, "task-owned-by-another-bot", &["front refused: task 261205-othR is owned by bot watcher"]);
    refused(ctx.run(&BotActionArgs::Front { task: "261205-pErS".into() }).await.unwrap_err(), forbidden, "task-owned-by-nobody", &["front refused: task 261205-pErS is a person's task"]);
    refused(ctx.run(&BotActionArgs::Front { task: "261205-runT".into() }).await.unwrap_err(), conflict, "task-not-queued", &["task 261205-runT is running, not waiting in a queue"]);
    refused(ctx.run(&BotActionArgs::Front { task: "261205-cloS".into() }).await.unwrap_err(), conflict, "task-closed", &["front refused: task 261205-cloS is already closed (completed)"]);
    refused(ctx.run(&BotActionArgs::Front { task: "261205-mErG".into() }).await.unwrap_err(), forbidden, "merge-ticket-needs-a-person", &["261205-mErG is a merge ticket; bot nightwatch may not front it"]);
    refused(ctx.run(&BotActionArgs::Front { task: "261205-nOnE".into() }).await.unwrap_err(), axum::http::StatusCode::NOT_FOUND, "task-not-found", &["261205-nOnE"]);
    refused(ctx.run(&BotActionArgs::Front { task: "261205-stpT".into() }).await.unwrap_err(), conflict, "task-not-queued", &["261205-stpT is running, not waiting in a queue"]);
    let chat = BotActionToolContext::control(state.clone(), f.person.clone(), RoundStarter::Person);
    refused(chat.run(&BotActionArgs::Front { task: "261205-ownT".into() }).await.unwrap_err(), forbidden, "bot-action-not-a-bot", &["261205-p3rs is not a bot session"]);
    refused(BotActionArgs::parse(&json!({"action": "front"})).unwrap_err(), axum::http::StatusCode::BAD_REQUEST, "bot-action-refused", &["front needs `task`"]);
    refused(BotActionArgs::parse(&json!({"action": "front", "task": "261205-ownT", "reason": "x"})).unwrap_err(), axum::http::StatusCode::BAD_REQUEST, "bot-action-refused", &["`reason` does not belong to front"]);
    assert_eq!(slot_row(&f, "261205-ownT").result.as_ref().unwrap()["front"], Value::Null, "the queued task was not moved");
    assert!(lines(&f, &f.nightwatch).await.is_empty(), "a refusal writes no line");
    assert!(f.store.activities_of("261205-runT").unwrap().iter().all(|a| a.kind != "slot"), "a running task got no slot row");

    let mut refused_by_the_route = action_ctx(&f, &f.nightwatch, RoundStarter::Itself, LandDouble::made());
    let route = FrontingDouble::refusing("task-not-queued", "task 261205-ownT is running, not waiting in a queue");
    refused_by_the_route.fronting = route.clone();
    refused(refused_by_the_route.run(&BotActionArgs::Front { task: "261205-ownT".into() }).await.unwrap_err(), conflict, "task-not-queued", &["261205-ownT is running, not waiting in a queue"]);
    assert_eq!(route.fronted(), vec![("261205-ownT".to_owned(), "nightwatch".to_owned())], "the refusal is the route's, passed through with the bot as the actor");

    let host = crate::api::front_as(&state, "261205-ownT", "host").await.unwrap();
    assert_eq!((host["slot"]["fronted"]["by"].as_str(), host["front"]["passed"].as_array().unwrap().len()), (Some("host"), 0), "a person may move any queued task of the project: {host}");
    assert_eq!(slot_row(&f, "261205-ownT").result.as_ref().unwrap()["front"][0]["by"], "host");
    let watcher = crate::api::front_as(&state, "261205-ownT", "watcher").await.unwrap_err();
    refused(watcher, forbidden, "task-owned-by-another-bot", &["task 261205-ownT is owned by bot nightwatch; watcher may not move to the front of it"]);
    let _ = std::fs::remove_dir_all(&f.d);
}
