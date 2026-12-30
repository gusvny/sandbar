use super::*;
use self::reports::{get, served};

async fn front(base: &str, id: &str, actor: &str) -> (StatusCode, Value) {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let r = http.post(format!("{base}/v1/tasks/{id}/front")).header("x-sandbar-actor", actor).send().await.unwrap();
    let status = r.status();
    let text = r.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or_else(|_| json!(text)))
}

fn slot_row(store: &Store, id: &str) -> crate::store::ActivityRow {
    store.activities_of(id).unwrap().into_iter().rev().find(|a| a.kind == "slot").unwrap()
}

#[tokio::test]
async fn a_queued_task_is_moved_to_the_front_of_its_line_by_the_route_and_the_rest_is_refused_by_name() {
    let d = crate::test_dir("api-front");
    let store = Store::open(&d).unwrap();
    store.insert_task(&an_owner_task("261222-fRsT", Some("nightwatch"), None, "quickdev")).unwrap();
    a_bot_session(&store, "demo", "nightwatch", "261222-b0t1");
    a_bot_session(&store, "demo", "watcher", "261222-b0t2");
    let base = served(an_api_state(&d, store.clone(), "http://127.0.0.1:1").await).await;
    assert!(store.blocking().round_slot("261222-fRsT", "demo", "nightwatch", 1, 1).await.unwrap().started);
    for (id, owner) in [("261222-sCnd", Some("nightwatch")), ("261222-tHrd", Some("nightwatch")), ("261222-hOsT", None)] {
        store.insert_task(&an_owner_task(id, owner, None, "quickdev")).unwrap();
    }
    assert_eq!(store.blocking().round_slot("261222-sCnd", "demo", "nightwatch", 1, 1).await.unwrap().place, 1);
    assert_eq!(store.blocking().round_slot("261222-tHrd", "demo", "nightwatch", 1, 1).await.unwrap().place, 2);

    let (status, v) = front(&base, "261222-tHrd", "host").await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["id"], "261222-tHrd");
    assert_eq!(v["state"], "queued", "{v}");
    assert_eq!(v["slot"]["place"], 1, "{}", v["slot"]);
    assert_eq!(v["slot"]["fronted"]["by"], "host", "the task as the detail reads it says who moved it: {}", v["slot"]);
    assert_eq!(v["front"]["priority"], 1);
    assert_eq!(v["front"]["passed"], json!(["261222-sCnd"]), "{v}");
    let slot = slot_row(&store, "261222-tHrd");
    assert_eq!(Some(slot.id), v["front"]["activity_id"].as_i64(), "the answer names the slot row that was moved");
    assert_eq!(slot.result.as_ref().unwrap()["front"][0]["by"], "host", "the slot activity records the actor: {slot:?}");
    assert!(slot.reason.as_deref().unwrap().ends_with("1st in line"), "{}", slot.reason.as_deref().unwrap());
    let passed = slot_row(&store, "261222-sCnd");
    assert!(passed.reason.as_deref().unwrap().ends_with("2nd in line"), "the one it passed has its line written again: {}", passed.reason.as_deref().unwrap());
    assert_eq!(passed.result.as_ref().unwrap()["place"], 2);
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let page = http.get(format!("{base}/v1/events?since=0")).send().await.unwrap().json::<Value>().await.unwrap();
    let said: Vec<(String, String)> = page["events"].as_array().unwrap().iter().map(|e| (e["task"].as_str().unwrap().to_owned(), e["change"].to_string())).collect();
    assert_eq!(said.len(), 2, "one event per task whose line changed: {said:?}");
    assert!(said.iter().any(|(task, change)| task == "261222-sCnd" && change.contains("\"place\":2")), "{said:?}");
    assert!(said.iter().any(|(task, change)| task == "261222-tHrd" && change.contains("\"front\":true") && change.contains("\"actor\":\"host\"") && change.contains("\"passed\":1")), "{said:?}");
    let (status, detail) = get(&base, "/v1/tasks/261222-tHrd").await;
    assert_eq!(status, StatusCode::OK);
    let detail: Value = serde_json::from_str(&detail).unwrap();
    assert_eq!(detail["slot"]["fronted"]["by"], "host", "{detail}");

    let (status, e) = front(&base, "261222-fRsT", "host").await;
    assert_eq!((status, e["error"].as_str()), (StatusCode::CONFLICT, Some("task-not-queued")), "{e}");
    assert!(e["message"].as_str().unwrap().contains("task 261222-fRsT is running, not waiting in a queue: only a queued task can be moved to the front"), "{e}");
    let (status, e) = front(&base, "261222-hOsT", "host").await;
    assert_eq!((status, e["error"].as_str()), (StatusCode::CONFLICT, Some("task-not-queued")), "{e}");
    assert!(e["message"].as_str().unwrap().contains("task 261222-hOsT is pending, not waiting in a queue"), "{e}");
    store.close_task("261222-hOsT", "canceled", 1).unwrap();
    let (status, e) = front(&base, "261222-hOsT", "host").await;
    assert_eq!((status, e["error"].as_str()), (StatusCode::CONFLICT, Some("task-closed")), "{e}");
    let (status, e) = front(&base, "261222-n0ne", "host").await;
    assert_eq!((status, e["error"].as_str()), (StatusCode::NOT_FOUND, Some("task-not-found")), "{e}");
    let (status, e) = front(&base, "261222-tHrd", "watcher").await;
    assert_eq!((status, e["error"].as_str()), (StatusCode::FORBIDDEN, Some("task-owned-by-another-bot")), "{e}");
    assert!(e["message"].as_str().unwrap().contains("task 261222-tHrd is owned by bot nightwatch; watcher may not move to the front of it"), "{e}");
    assert_eq!(slot_row(&store, "261222-tHrd").result.as_ref().unwrap()["front"].as_array().unwrap().len(), 1, "a refusal moves nothing");

    let (status, v) = front(&base, "261222-sCnd", "nightwatch").await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["front"]["passed"], json!(["261222-tHrd"]), "the bot moves its own task past the one the person moved: {v}");
    assert_eq!(v["slot"]["fronted"]["by"], "nightwatch", "{}", v["slot"]);
    assert_eq!(slot_row(&store, "261222-sCnd").result.as_ref().unwrap()["front"][0]["by"], "nightwatch", "the bot is the actor on the record");

    store.close_task("261222-fRsT", "completed", 1).unwrap();
    let third = store.blocking().round_slot("261222-tHrd", "demo", "nightwatch", 1, 1).await.unwrap();
    assert!(!third.started && third.place == 2, "the task moved first does not start before the one moved after it: {third:?}");
    let second = store.blocking().round_slot("261222-sCnd", "demo", "nightwatch", 1, 1).await.unwrap();
    assert!(second.started && second.waited, "{second:?}");
    let _ = std::fs::remove_dir_all(&d);
}
