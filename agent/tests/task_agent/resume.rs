fn non_system_messages(body: &Value) -> Vec<Value> {
    body["messages"].as_array().unwrap().iter().filter(|m| m["role"] != "system").cloned().collect::<Vec<_>>()
}

fn assert_tool_calls_paired(messages: &[Value]) {
    for (i, message) in messages.iter().enumerate() {
        let Some(calls) = message["tool_calls"].as_array() else { continue };
        for call in calls {
            let id = call["id"].as_str().unwrap_or_default();
            assert!(!id.is_empty(), "a tool call carries an id: {call}");
            let paired = messages[i + 1..].iter().any(|next| {
                if next["role"] == "user" {
                    return false;
                }
                next["role"] == "tool" && next["tool_call_id"].as_str() == Some(id)
            });
            assert!(paired, "tool call {id} has a tool result before the next user turn in {messages:?}");
        }
    }
}

async fn run_unreported_first_round(f: &Fixture) -> RoundOut {
    let script1 = vec![
        sse_text("Reading calc.py to test option B.") + &sse_tool("call-resume-1", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n",
        sse_text_done("I ruled out option B after reading calc.py.") + "data: [DONE]\n\n",
    ];
    let (url1, st1) = scripted_gateway(script1).await;
    let ctx1 = Ctx { gateway: Gateway::with_proxy(&url1, &url1), ..f.ctx.clone() };
    let out1 = run_round_n(&ctx1, &f.input, 1).await;
    assert_eq!(out1.status, "failed", "round one stopped without a report: {:?}", out1.report);
    assert_eq!(st1.bodies.lock().unwrap().len(), 2);
    out1
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_rounds_resume_replays_prior_messages_and_appends_continuation() {
    let f = fixture("task-agent-resume-history", "261228-AbCd");
    let script1 = vec![
        sse_text("Reading calc.py to test option B.") + &sse_tool("call-resume-1", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n",
        sse_text_done("I ruled out option B after reading calc.py.") + "data: [DONE]\n\n",
    ];
    let (url1, st1) = scripted_gateway(script1).await;
    let ctx1 = Ctx { gateway: Gateway::with_proxy(&url1, &url1), ..f.ctx.clone() };
    let out1 = run_round_n(&ctx1, &f.input, 1).await;
    assert_eq!(out1.status, "failed", "round one stopped without a report: {:?}", out1.report);
    agent_row(&f, 1, "failed", None, out1.report.clone(), Some("heartbeat rejected: activity cancelled or timed out"));

    let b1 = st1.bodies.lock().unwrap();
    let round1_context_before_last_reply = non_system_messages(&b1[1]);
    drop(b1);

    let (url2, st2) = scripted_gateway(vec![report_body("done", "Picked up where the interrupted round left off")]).await;
    let ctx2 = Ctx { gateway: Gateway::with_proxy(&url2, &url2), ..f.ctx.clone() };
    let mut input2 = f.input.clone();
    input2.round = 2;
    input2.resume = true;
    input2.rework = false;
    input2.spec = "Change calc.py.\n\nContinue.".to_owned();
    let out2 = run_round_n(&ctx2, &input2, 2).await;
    assert_eq!(out2.status, "done", "{:?}", out2.report);

    let b2 = st2.bodies.lock().unwrap();
    let round2_messages = non_system_messages(&b2[0]);
    assert_eq!(
        &round2_messages[..round1_context_before_last_reply.len()],
        &round1_context_before_last_reply[..],
        "round two starts with round one's provider messages unchanged, in order"
    );
    let assistant_after_prefix: Vec<&str> = round2_messages[round1_context_before_last_reply.len()..round2_messages.len() - 1]
        .iter()
        .filter(|m| m["role"] == "assistant")
        .filter_map(|m| m["content"].as_str())
        .collect();
    assert!(assistant_after_prefix.iter().any(|t| t.contains("I ruled out option B after reading calc.py.")), "the rest of round one's assistant output precedes the continuation: {round2_messages:?}");
    let last = &round2_messages[round2_messages.len() - 1];
    assert_eq!(last["role"], "user", "the continuation user message is last");
    let last_text = message_text(last);
    assert!(last_text.contains("heartbeat rejected: activity cancelled or timed out"), "{last_text}");
    assert!(last_text.contains("Worktree files and uncommitted changes were kept as they were"), "{last_text}");
    assert!(last_text.contains("git status and git diff"), "{last_text}");
    assert!(last_text.contains("Ticket spec:\nChange calc.py."), "{last_text}");
    assert_tool_calls_paired(&round2_messages);
    drop(b2);

    let p1 = sandbar_agent::transcript::task_round_transcript_path(&f.ctx.data_dir, &f.task, "agent", 1);
    let p2 = sandbar_agent::transcript::task_round_transcript_path(&f.ctx.data_dir, &f.task, "agent", 2);
    assert_eq!(p1.parent(), p2.parent());
    let entries2 = sandbar_agent::history::transcript_entries(&p2).await.unwrap();
    let verify = sandbar_agent::request::verify(&entries2, sandbar_agent::history::HistoryPolicy::default()).await;
    assert!(verify.clean(), "request verify stays clean on round two's transcript: {verify:?}");
    let projected = rpi_harness::session::context::build_session_context(
        &entries2,
        &rpi_harness::session::context::SessionContextBuildOptions {
            entry_transforms: Vec::new(),
            entry_projectors: sandbar_agent::history::entry_projectors(),
        },
    );
    let wire = rpi_harness::messages::convert_to_llm(projected.messages);
    assert!(matches!(wire.first(), Some(rpi_ai::types::Message::User(_))), "round two's own persisted transcript starts with its user prompt");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rework_round_with_resume_true_keeps_a_fresh_conversation() {
    let f = fixture("task-agent-rework-history", "261228-RwAb");
    let _ = run_unreported_first_round(&f).await;

    let (url2, st2) = scripted_gateway(vec![report_body("done", "Rework round done")]).await;
    let ctx2 = Ctx { gateway: Gateway::with_proxy(&url2, &url2), ..f.ctx.clone() };
    let mut input2 = f.input.clone();
    input2.round = 2;
    input2.resume = true;
    input2.rework = true;
    input2.spec = "Address the review findings.".to_owned();
    let out2 = run_round_n(&ctx2, &input2, 2).await;
    assert_eq!(out2.status, "done");

    let b2 = st2.bodies.lock().unwrap();
    let round2_messages = non_system_messages(&b2[0]);
    assert_eq!(round2_messages.len(), 1, "a planned rework round starts with only its own user brief: {round2_messages:?}");
    let text = message_text(&round2_messages[0]);
    assert!(text.contains("Ticket spec:\nAddress the review findings."), "{text}");
    assert!(!text.contains("Previous attempt (agent round"), "{text}");
    assert!(!b2[0].to_string().contains("I ruled out option B after reading calc.py."));
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrupt_or_missing_prior_transcript_falls_back_to_a_fresh_conversation() {
    for case in ["corrupt", "missing"] {
        let f = fixture(&format!("task-agent-fallback-{case}"), &format!("261228-Fb{}", if case == "corrupt" { "a1" } else { "b2" }));
        let prior_path = sandbar_agent::transcript::task_round_transcript_path(&f.ctx.data_dir, &f.task, "agent", 1);
        if case == "corrupt" {
            std::fs::create_dir_all(prior_path.parent().unwrap()).unwrap();
            std::fs::write(&prior_path, "garbage\n{\"broken\":\n").unwrap();
        }
        let (url2, st2) = scripted_gateway(vec![report_body("done", "Fresh round succeeded")]).await;
        let ctx2 = Ctx { gateway: Gateway::with_proxy(&url2, &url2), ..f.ctx.clone() };
        let mut input2 = f.input.clone();
        input2.round = 2;
        input2.resume = true;
        input2.rework = false;
        input2.spec = "Change calc.py.\n\nContinue.".to_owned();
        let out2 = run_round_n(&ctx2, &input2, 2).await;
        assert_eq!(out2.status, "done", "{case} prior transcript never fails the resumed round: {:?}", out2.report);

        let b2 = st2.bodies.lock().unwrap();
        let round2_messages = non_system_messages(&b2[0]);
        assert_eq!(round2_messages.len(), 1, "{case}: fresh session sends only the new brief");
        let text = message_text(&round2_messages[0]);
        assert!(text.contains("Ticket spec:\nChange calc.py."), "{text}");
        assert!(!text.contains("Previous attempt (agent round"), "{text}");
        drop(b2);

        let p2 = sandbar_agent::transcript::task_round_transcript_path(&f.ctx.data_dir, &f.task, "agent", 2);
        let entries2 = sandbar_agent::history::transcript_entries(&p2).await.unwrap();
        assert!(sandbar_agent::request::verify(&entries2, sandbar_agent::history::HistoryPolicy::default()).await.clean());
        let _ = std::fs::remove_dir_all(f.d);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_rounds_budget_selection_trims_the_replayed_history() {
    let big = format!("{NOTES}{}\n", "a line of notes that goes on for a while and then some more".repeat(320));
    let f = fixture_with_file("task-agent-resume-trim", "261228-Trm1", Some(("big.txt", &big)));
    let catalogue = json!({"data": [{"id": "deepseek-v4-flash", "context_window": 8_000, "max_output_tokens": 1_000}]});
    let mut script1 = Vec::new();
    for i in 0..12 {
        script1.push(sse_text("reading big.txt") + &sse_tool(&format!("read-big-{i}"), "read", json!({"path": "big.txt"})) + "data: [DONE]\n\n");
    }
    script1.push(sse_text_done("Read big.txt twelve times and stopped") + "data: [DONE]\n\n");
    let (url1, _st1) = scripted_gateway_catalogue(script1, catalogue.clone()).await;
    let ctx1 = Ctx { gateway: Gateway::with_proxy(&url1, &url1), ..f.ctx.clone() };
    let out1 = run_round_n(&ctx1, &f.input, 1).await;
    assert_eq!(out1.status, "failed");
    agent_row(&f, 1, "failed", None, out1.report.clone(), Some("heartbeat rejected: activity cancelled or timed out"));

    let (url2, st2) = scripted_gateway_catalogue(vec![report_body("done", "Continued after trim")], catalogue).await;
    let ctx2 = Ctx { gateway: Gateway::with_proxy(&url2, &url2), ..f.ctx.clone() };
    let mut input2 = f.input.clone();
    input2.round = 2;
    input2.resume = true;
    input2.rework = false;
    let out2 = run_round_n(&ctx2, &input2, 2).await;
    assert_eq!(out2.status, "done", "{:?}", out2.report);

    let trims = trim_entries(&out2.transcript).await;
    assert!(!trims.is_empty(), "round two's trim hook recorded the replayed history");
    assert_eq!(trims[0].ground, sandbar_agent::trim::Ground::Cap);
    assert!(trims[0].before > 20_000 && trims[0].after < trims[0].before, "trim estimate sees the prior history: {trims:?}");
    assert_eq!(out2.report["trims"]["count"].as_u64().unwrap_or(0), trims.len() as u64);

    let b2 = st2.bodies.lock().unwrap();
    let results = results_of(&b2[0]);
    let full_copies = results.iter().filter(|r| r.len() > 10_000).count();
    let stubs = results.iter().filter(|r| r.starts_with("[tool result trimmed:")).count();
    assert!(stubs > 0 && full_copies < 12, "replayed history on the wire carries trim stubs: {full_copies} full, {stubs} stubs");
    drop(b2);

    let p2 = sandbar_agent::transcript::task_round_transcript_path(&f.ctx.data_dir, &f.task, "agent", 2);
    let entries2 = sandbar_agent::history::transcript_entries(&p2).await.unwrap();
    assert!(sandbar_agent::request::verify(&entries2, sandbar_agent::history::HistoryPolicy::default()).await.clean());
    let _ = std::fs::remove_dir_all(f.d);
}
