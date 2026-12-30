async fn history_entries(path: &Path) -> Vec<(String, u64, Option<String>, bool)> {
    sandbar_agent::history::transcript_entries(path)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Custom(custom) if custom.custom_type == sandbar_agent::history::HISTORY_ENTRY_TYPE => {
                let data = custom.data.clone().unwrap_or(Value::Null);
                Some((
                    data.get("summary").and_then(Value::as_str).unwrap_or("").to_owned(),
                    data.get("summarised_tokens").and_then(Value::as_u64).unwrap_or(0),
                    data.get("upto").and_then(Value::as_str).map(str::to_owned),
                    data.get("refresh").and_then(Value::as_bool).unwrap_or(false),
                ))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_300k_token_session_sends_at_most_the_window_and_its_summary() {
    let ws = test_dir("sessions-history-window");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261204-h1st", "demo", "Orca", false);
    let path = a_long_transcript(&ws, &mut s, 40, 7_500).await;
    store.insert_session(&s).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() > 1_000_000, "the fixture is a transcript of megabytes, as the host's was 8 MB");

    let (url, calls, bodies) = scripted_gateway_recording(vec![
        sse_text("## Goal\nkeep the session going", "stop") + "data: [DONE]\n\n",
        sse_text("Answer within the window.", "stop") + "data: [DONE]\n\n",
    ])
    .await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", sandbar_agent::history::HistoryPolicy::default()).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "one summary call and one turn call");

    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2);
    let summary_request = request_tokens(&bodies[0]);
    assert!(summary_request >= 100_000, "the summary call reads what fell out: {summary_request} tokens");
    let sent = request_tokens(&bodies[1]);
    let window = sandbar_agent::history::WINDOW_TOKENS;
    assert!(sent <= window + 20_000, "the turn's context is the window plus a summary, not the 300k conversation: {sent} tokens against a {window} window");

    let entries = history_entries(&path).await;
    assert_eq!(entries.len(), 1, "one summary was written: {entries:?}");
    let (summary, summarised, upto, refresh) = &entries[0];
    assert!(summary.contains("keep the session going"), "the model's own words are the summary: {summary}");
    assert!(*summarised >= 100_000, "it says how much it covers: {summarised}");
    assert!(upto.is_some() && !refresh, "the first summary covers through a message and is no refresh");
    assert_eq!(outcome.history_cap, Some(window as i64), "the turn records the window it ran under");
    assert!(outcome.history_dropped.unwrap_or(0) > 0, "…and how many messages fell out");

    let usage = read_context(&path, 1_000_000).await.unwrap();
    assert!(usage.summarised_tokens >= 100_000, "the view carries the summary's size: {usage:?}");
    assert_eq!(usage.view()["summarised_tokens"].as_u64(), Some(usage.summarised_tokens), "…in the context object the API serves");
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_summary_is_refreshed_when_another_fifty_k_falls_out_and_a_resume_recomputes_it() {
    let ws = test_dir("sessions-history-refresh");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261204-h1s2", "demo", "Orca", false);
    let path = a_long_transcript(&ws, &mut s, 40, 7_500).await;
    store.insert_session(&s).unwrap();
    let policy = sandbar_agent::history::HistoryPolicy::default();

    let (url, _calls, bodies) = scripted_gateway_recording(vec![
        sse_text("first summary", "stop") + "data: [DONE]\n\n",
        sse_text("first answer", "stop") + "data: [DONE]\n\n",
    ])
    .await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "first question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(history_entries(&path).await.len(), 1);

    let plan = sandbar_agent::history::read_plan(&path, &policy).await.unwrap();
    assert!(!plan.needs_summary && plan.fell_out_tokens == plan.summarised_tokens, "the file alone says no summary is due: {plan:?}");
    let (url, _calls, resumed_bodies) = scripted_gateway_recording(vec![sse_text("second answer", "stop") + "data: [DONE]\n\n"]).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "second question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(history_entries(&path).await.len(), 1, "nothing more fell out: no second summary");
    let resumed_bodies = resumed_bodies.lock().unwrap().clone();
    assert_eq!(resumed_bodies.len(), 1, "the resumed turn made one model call, no summary call: {} calls", resumed_bodies.len());
    let sent = request_tokens(&resumed_bodies[0]);
    assert!(sent <= sandbar_agent::history::WINDOW_TOKENS + 20_000, "the resumed turn is windowed: {sent} tokens");
    assert!(resumed_bodies[0].to_string().contains("Summary of the earlier conversation"), "the summary the file already held reached the model on the resumed turn");

    let storage = JsonlSessionStorage::load(transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new())).await.unwrap();
    let writing = HarnessSession::new(Arc::new(storage), None);
    writing.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(sized_text(10_000)), 0))).await.unwrap();
    writing.append_message(assistant_text(&sized_text(10_000))).await.unwrap();
    drop(writing);
    let (url, _calls, _bodies) = scripted_gateway_recording(vec![sse_text("third answer", "stop") + "data: [DONE]\n\n"]).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "third question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(history_entries(&path).await.len(), 1, "20k under the 50k refresh: the summary stands");

    let storage = JsonlSessionStorage::load(transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new())).await.unwrap();
    let writing = HarnessSession::new(Arc::new(storage), None);
    writing.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(sized_text(25_000)), 0))).await.unwrap();
    writing.append_message(assistant_text(&sized_text(25_000))).await.unwrap();
    drop(writing);
    let (url, _calls, bodies) = scripted_gateway_recording(vec![
        sse_text("second summary", "stop") + "data: [DONE]\n\n",
        sse_text("fourth answer", "stop") + "data: [DONE]\n\n",
    ])
    .await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "fourth question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    let entries = history_entries(&path).await;
    assert_eq!(entries.len(), 2, "another 50k fell out: the summary was refreshed: {entries:?}");
    assert!(entries[1].3, "the second one says it is a refresh");
    assert!(entries[1].0.contains("second summary"));
    assert!(entries[1].1 >= entries[0].1, "it covers at least what the first one did: {} -> {}", entries[0].1, entries[1].1);
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2, "the refresh call and the turn");
    let refresh_tokens = request_tokens(&bodies[0]);
    assert!(refresh_tokens < 100_000, "the refresh reads what is new since the first summary, not the whole file: {refresh_tokens} tokens");
    assert!(request_tokens(&bodies[1]) <= sandbar_agent::history::WINDOW_TOKENS + 20_000);
    let _ = std::fs::remove_dir_all(ws);
}

async fn usage_entries(path: &Path) -> Vec<Value> {
    sandbar_agent::history::transcript_entries(path)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Custom(custom) if custom.custom_type == USAGE_ENTRY_TYPE => custom.data,
            _ => None,
        })
        .collect()
}

async fn write_usage_entry(path: &Path, ws: &Path, data: Value) {
    let storage = JsonlSessionStorage::load(transcript_fs(ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new())).await.unwrap();
    HarnessSession::new(Arc::new(storage), None).append_custom_entry(USAGE_ENTRY_TYPE, Some(data)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_turn_keeps_its_whole_request_within_the_budget_and_says_what_the_provider_counted() {
    let ws = test_dir("sessions-budget-whole-request");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261214-bdg1", "demo", "Orca", false);
    let path = a_long_transcript(&ws, &mut s, 20, 10_000).await;
    store.insert_session(&s).unwrap();
    let policy = sandbar_agent::history::HistoryPolicy::default();
    let (url, _calls, bodies) = scripted_gateway_recording(vec![sse_text("## Goal\nkeep going", "stop") + "data: [DONE]\n\n", sse_text("Answer within the budget.", "stop") + "data: [DONE]\n\n"]).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    let selection = outcome.selection.as_ref().expect("the turn selected its request against the budget");
    assert!(selection.estimate <= sandbar_agent::budget::SESSION_BUDGET_TOKENS, "the whole request is within the budget: {}", selection.data());
    assert!(selection.fixed_tokens > 1_000, "the fixed part counts the system prompt and the tool schemas: {}", selection.fixed_tokens);
    assert_eq!((selection.calibration(), selection.stubs.count(), selection.dropped_turns), (1.0, 0, 0), "200k of history under a 150k window: the rolling window already fitted it, the budget needs nothing more: {}", selection.data());
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2, "50k fell out of the rolling window: the summary call, then the turn");
    let sent = request_tokens(&bodies[1]);
    assert!(sent <= sandbar_agent::history::WINDOW_TOKENS + 20_000, "{sent} tokens sent");

    let usage = usage_entries(&path).await;
    assert_eq!(usage.len(), 1, "one usage entry: {usage:?}");
    assert_eq!(usage[0].get("calibration"), None, "the usage entry no longer keeps a calibration of its own: each request record carries the frame it was selected under: {}", usage[0]);
    assert_eq!(usage[0]["context"]["measured"], Value::Null, "no request of this session has been counted yet, and the entry says so: {}", usage[0]);
    assert_eq!(usage[0]["context"]["estimate"], json!(selection.estimate), "the usage entry says the estimate reached: {}", usage[0]);
    assert_eq!(usage[0]["context"]["raw_estimate"], json!(selection.raw_estimate));
    assert_eq!(usage[0]["context"]["budget"], json!(sandbar_agent::budget::SESSION_BUDGET_TOKENS));
    let meter = outcome.meter.as_ref().expect("the meter was written");
    assert_eq!((meter.context_tokens, meter.window_tokens), (Some(selection.estimate as i64), sandbar_agent::budget::SESSION_BUDGET_TOKENS as i64), "a turn the provider counted on no call shows the estimate of the whole request against the budget");
    assert!(meter.line().contains(&format!("context {} of a 150k budget", sandbar_agent::history::tokens_short(selection.estimate))), "{}", meter.line());

    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let report = sandbar_agent::request::verify(&entries, policy).await;
    assert!(report.clean(), "the request is rebuilt from the transcript under the frame its own record carries: {}", report.text());
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transcript_from_before_request_records_carried_estimates_hands_over_its_last_calibration() {
    let ws = test_dir("sessions-budget-calibration");
    std::fs::create_dir_all(&ws).unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261214-bdg2", "demo", "Orca", false);
    let _path = a_long_transcript(&ws, &mut s, 20, 10_000).await;
    store.insert_session(&s).unwrap();
    let policy = sandbar_agent::history::HistoryPolicy::default();
    let (url, _calls, plain_bodies) = scripted_gateway_recording(vec![sse_text("## Goal\nkeep going", "stop") + "data: [DONE]\n\n", sse_text("plain", "stop") + "data: [DONE]\n\n"]).await;
    let plain = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(plain.status, "done", "{:?}", plain.error);
    let plain_bodies = plain_bodies.lock().unwrap().clone();
    assert_eq!(plain_bodies.len(), 2, "the summary call, then the turn");
    let plain_sent = request_tokens(&plain_bodies[1]);

    let mut doubled = session("261214-bdg3", "demo", "Orca, calibrated", false);
    let path2 = a_long_transcript(&ws, &mut doubled, 20, 10_000).await;
    store.insert_session(&doubled).unwrap();
    write_usage_entry(&path2, &ws, json!({"token_id": "tok-0", "usage": null, "calibration": 2.0})).await;
    let (url, _calls, doubled_bodies) = scripted_gateway_recording(vec![sse_text("## Goal\nkeep going", "stop") + "data: [DONE]\n\n", sse_text("doubled", "stop") + "data: [DONE]\n\n"]).await;
    let doubled = a_windowed_turn(&ws, &store, &doubled, &url, "and now the question", policy).await;
    assert_eq!(doubled.status, "done", "{:?}", doubled.error);
    let selection = doubled.selection.as_ref().expect("selected");
    assert_eq!(selection.calibration(), 2.0, "until a request record carries an estimate, the usage entry's calibration is what the turn estimates with: {}", selection.data());
    assert_eq!(selection.measured, None, "an old calibration names no request the provider counted: {}", selection.data());
    assert!(selection.estimate <= sandbar_agent::budget::SESSION_BUDGET_TOKENS, "the corrected estimate selects to the budget: {}", selection.data());
    assert!(selection.dropped_turns > 0, "a raw 150k at calibration 2 is 300k: turns go until it fits: {}", selection.data());
    let doubled_bodies = doubled_bodies.lock().unwrap().clone();
    assert_eq!(doubled_bodies.len(), 2, "the summary call, then the turn");
    let doubled_sent = request_tokens(&doubled_bodies[1]);
    assert!(doubled_sent < plain_sent, "the calibrated turn sends less: {doubled_sent} vs {plain_sent} tokens");
    let entries = sandbar_agent::history::transcript_entries(&path2).await.unwrap();
    let report = sandbar_agent::request::verify(&entries, policy).await;
    assert!(report.clean(), "the dropped request is rebuilt from the transcript under the frame its own record carries: {}", report.text());
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_budget_is_enforced_in_the_provider_s_terms() {
    let ws = test_dir("sessions-budget-provider-terms");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("hello.txt"), "hi\n").unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261221-bdg4", "demo", "Orca", false);
    let path = a_long_transcript(&ws, &mut s, 20, 10_000).await;
    store.insert_session(&s).unwrap();
    let policy = sandbar_agent::history::HistoryPolicy::default();
    let budget = sandbar_agent::budget::SESSION_BUDGET_TOKENS;
    let density = 3.0;
    let within = |tokens: usize| tokens <= budget + budget / 20;

    let (url, _calls, bodies) = counting_gateway(vec!["summary", "tool", "answer"], density).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 3, "the summary call, a tool call, then the answer");
    let first = counted_tokens(&bodies[1], density);
    assert!(first > 2 * budget, "a session the provider has not counted yet is estimated as it is: the first call leaves at the estimate and the provider counts {first} for it");
    let second = counted_tokens(&bodies[2], density);
    assert!(within(second), "the call after an answer is sized by what the provider counted on that answer: {second} against a {budget} budget");
    assert_eq!(outcome.selection.as_ref().map(|selection| selection.measured), Some(None), "the first call stood on nothing: {}", outcome.selection.as_ref().map(|s| s.data()).unwrap_or_default());

    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let (records, unreadable) = sandbar_agent::request::records(&entries);
    assert!(unreadable.is_empty(), "{unreadable:?}");
    assert_eq!(records.len(), 3, "the summary call and the two turn calls");
    assert_eq!(records[0].raw_estimate, None, "the summary call is not the conversation and carries no estimate");
    let raw = records[1].raw_estimate.expect("a turn call carries the agent's estimate of its request");
    assert_eq!(records[1].budget.as_ref().map(|frame| frame.measured), Some(None));
    let anchored = records[2].budget.as_ref().expect("a turn call carries the frame it was selected under");
    assert_eq!(anchored.measured, Some(first), "the second call stands on the provider's count of the first");
    assert!((anchored.calibration - first as f64 / raw as f64).abs() < 1e-9, "at the density the provider counted it: {}", anchored.calibration);
    assert!(anchored.estimate(records[2].raw_estimate.unwrap()) <= budget, "and is selected until its count plus the change since is within the budget");

    let last = sandbar_agent::usage::prompt_counted(records[2].usage.as_ref()).expect("the provider counted the last call");
    assert_eq!(last, second);
    let meter = outcome.meter.as_ref().expect("the meter was written");
    assert_eq!(meter.context_tokens, Some(last as i64), "the meter's context is what the provider counted on the turn's last answered call, not the estimate");
    assert!(meter.line().contains(&format!("context {} of a 150k budget", sandbar_agent::history::tokens_short(last))), "{}", meter.line());
    let usage = usage_entries(&path).await;
    assert_eq!(usage[0]["context"]["measured"], Value::Null, "the usage entry says the first call had no count to stand on: {}", usage[0]);
    let report = sandbar_agent::request::verify(&entries, policy).await;
    assert!(report.clean(), "each request is rebuilt under the frame its own record carries: {}", report.text());

    let (url, _calls, bodies) = counting_gateway(vec!["answer"], density).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the second question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 1, "nothing more fell out of the window: one call, no summary call");
    let next = counted_tokens(&bodies[0], density);
    assert!(within(next), "a turn's first call stands on the count of the turn before's last call: {next} against a {budget} budget");
    let selection = outcome.selection.as_ref().expect("selected");
    assert_eq!(selection.measured, Some(last), "the selection names the request its estimate stands on: {}", selection.data());
    assert!(selection.estimate <= budget && selection.dropped_turns == 0, "the kept window already fits without dropping turns, within the budget in the provider's terms: {}", selection.data());
    assert_eq!(outcome.meter.as_ref().and_then(|meter| meter.context_tokens), Some(next as i64), "the meter says what the provider counted on this turn's call");
    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let report = sandbar_agent::request::verify(&entries, policy).await;
    assert!(report.clean(), "{}", report.text());
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_budget_holds_in_the_provider_s_terms_when_each_call_is_counted_denser_than_the_last() {
    let ws = test_dir("sessions-budget-denser-each-call");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("hello.txt"), "hi\n").unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261222-bdg5", "demo", "Orca", false);
    let path = a_long_transcript(&ws, &mut s, 20, 10_000).await;
    store.insert_session(&s).unwrap();
    let policy = sandbar_agent::history::HistoryPolicy::default();
    let budget = sandbar_agent::budget::SESSION_BUDGET_TOKENS;
    let within = |tokens: usize| tokens <= budget + budget / 20;
    let denser: f64 = 1.1;
    let density: Density = Arc::new(move |call| denser.powi(call as i32));
    let mut script = vec!["summary"];
    script.extend((0..10).map(|_| "tool"));
    script.push("answer");
    let (url, _calls, bodies) = counting_gateway_as(script.clone(), density.clone()).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    let bodies = bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), script.len(), "the summary call, a tool call each time, then the answer");
    assert_eq!(outcome.selection.as_ref().map(|selection| selection.measured), Some(None), "the first call stands on no count");
    let counted = |call: usize| counted_tokens(&bodies[call], density(call));
    for call in 2..bodies.len() {
        let counted = counted(call);
        assert!(within(counted), "call {call}, counted a tenth denser than the call before it: {counted} against a {budget} budget");
    }
    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let (records, unreadable) = sandbar_agent::request::records(&entries);
    assert!(unreadable.is_empty(), "{:?}", unreadable);
    assert_eq!(records.len(), script.len());
    for call in 2..bodies.len() {
        let frame = records[call].budget.as_ref().unwrap();
        assert_eq!(frame.measured, Some(counted(call - 1)), "call {call} is sized by what the provider counted on the call before it");
        let estimate = frame.estimate(records[call].raw_estimate.unwrap());
        assert!(within(estimate), "call {call}'s estimate, the count it stood on moved by the change since, is within a twentieth above the budget: {estimate}");
    }
    let report = sandbar_agent::request::verify(&entries, policy).await;
    assert!(report.clean(), "{}", report.text());
    let _ = std::fs::remove_dir_all(ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consecutive_calls_of_a_turn_keep_the_same_window_when_prompt_density_differs_by_block() {
    let ws = test_dir("sessions-budget-block-density");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("hello.txt"), "hi\n").unwrap();
    let store = Store::open(&ws.join("data")).unwrap();
    let mut s = session("261223-blk1", "demo", "Orca", false);
    let path = chat_transcript_path(&ws.join("data"), "demo", &s.id);
    create_transcript(&path, &s.id, &ws).await.unwrap();
    let storage = JsonlSessionStorage::load(transcript_fs(&ws), &path.to_string_lossy(), Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new())).await.unwrap();
    let session = HarnessSession::new(Arc::new(storage), None);
    for turn in 0..10 {
        let text = if turn == 1 || turn == 2 { format!("turn {turn}: {}", "界".repeat(14_000)) } else { format!("turn {turn}: {}", sized_text(2_600)) };
        session.append_message(rpi_agent::AgentMessage::User(UserMessage::new(UserContent::Text(text), turn as i64))).await.unwrap();
        let reply = if turn == 1 || turn == 2 { "界".repeat(14_000) } else { sized_text(2_600) };
        session.append_message(assistant_text(&reply)).await.unwrap();
    }
    drop(session);
    s.path = Some(path.to_string_lossy().into_owned());
    store.insert_session(&s).unwrap();
    let policy = sandbar_agent::history::HistoryPolicy::default();

    let script = vec!["tool", "tool", "tool", "tool", "answer"];
    let (url, _calls, bodies) = realistic_gateway(script.clone()).await;
    let outcome = a_windowed_turn(&ws, &store, &s, &url, "and now the question", policy).await;
    assert_eq!(outcome.status, "done", "{:?}", outcome.error);
    assert_eq!(bodies.lock().unwrap().len(), script.len());

    let entries = sandbar_agent::history::transcript_entries(&path).await.unwrap();
    let (records, unreadable) = sandbar_agent::request::records(&entries);
    assert!(unreadable.is_empty(), "{:?}", unreadable);
    assert_eq!(records.len(), script.len());
    let turn_records: Vec<_> = records.iter().filter(|record| record.kind == "turn").collect();
    assert_eq!(turn_records.len(), script.len());
    assert!(turn_records.iter().all(|record| record.budget.is_some()), "every turn call is selected against the budget");

    let windows: Vec<&[sandbar_agent::request::Item]> = turn_records.iter().map(|record| record.items.as_slice()).collect();
    let position: HashMap<&str, usize> = entries.iter().enumerate().map(|(i, entry)| (entry.id(), i)).collect();
    for pair in windows.windows(2) {
        let (before, after) = (pair[0], pair[1]);
        for item in after {
            if let Some(kept) = before.iter().find(|old| old.id == item.id) {
                assert_eq!(&kept.sha256, &item.sha256, "an item sent on one call keeps its content on the next: {}", item.id);
            } else {
                let index = position.get(item.id.as_str()).copied().unwrap_or(0);
                assert!(before.iter().all(|old| position.get(old.id.as_str()).copied().unwrap_or(usize::MAX) < index), "no older dropped item re-enters the window after newer ones");
            }
        }
    }
    let report = sandbar_agent::request::verify(&entries, policy).await;
    assert!(report.clean(), "{}", report.text());
    let _ = std::fs::remove_dir_all(ws);
}
