fn lease_for(ctx: &Ctx<Store, Gateway>, issued: &sandbar_ctl::gateway::Issued, task: &str, ttl_s: u64, bot: &str) -> Arc<RoundToken> {
    Arc::new(RoundToken::renewing(
        IssuedToken { id: issued.id.clone(), token: issued.token.clone(), expires_at: issued.expires_at },
        Renewal { task_id: task.to_owned(), project: "demo".to_owned(), ttl_s, bot: Some(bot.to_owned()) },
        Arc::new(ctx.gateway.clone()),
    ))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_whose_gateway_token_expires_while_it_runs_is_renewed_for_the_same_task_and_finishes() {
    let f = fixture("task-agent-renews", "261222-r3n3");
    let reading = sse_text("Reading the file.") + &sse_tool("call-1", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n";
    let (url, st) = expiring_gateway(vec![reading, report_body("done", "kept working past the token's expiry")], 3, 0, Duration::from_secs(4)).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let issued = ctx.gateway.issue_for(&f.input.task, "demo", 3, Some("Cod")).await.unwrap();
    assert!((1..=3).contains(&(issued.expires_at - chrono::Utc::now().timestamp())), "the token has three seconds to live: {}", issued.expires_at);
    let lease = lease_for(&ctx, &issued, &f.input.task, 3, "Cod");
    let out = tokio::time::timeout(Duration::from_secs(30), run_round_with_tools(&ctx, &f.input, lease.clone(), 1, None, |_| Vec::new()))
        .await.expect("the round ends").unwrap();
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(st.calls.load(Ordering::SeqCst), 2, "both model calls were answered");
    assert_eq!(lease.ids(), ["tok-1", "tok-2"], "the round moved on to a renewed token and kept the first on its record");
    let issued = st.issued.lock().unwrap().clone();
    assert_eq!(
        issued.iter().map(|i| (i.id.as_str(), i.task_id.as_str(), i.bot.as_deref())).collect::<Vec<_>>(),
        [("tok-1", "261222-r3n3", Some("Cod")), ("tok-2", "261222-r3n3", Some("Cod"))],
        "the renewed token is issued for the same task, as the same bot"
    );
    let events = st.events.lock().unwrap().clone();
    assert_eq!(events, ["issue:tok-1".to_owned(), "chat:tok-1:0".to_owned(), "list".to_owned(), "issue:tok-2".to_owned(), "chat:tok-2:1".to_owned()], "the second call renewed first: the gateway was asked about the old token, then for a new one, and answered the new one");
    let listed = ctx.gateway.list_tokens().await.unwrap();
    assert_eq!(
        listed.iter().map(|t| (t.id.as_str(), t.task_id.as_str(), t.state.as_deref())).collect::<Vec<_>>(),
        [("tok-1", "261222-r3n3", Some("expired")), ("tok-2", "261222-r3n3", Some("live"))],
        "the gateway's tokens table shows the renewed token for the task"
    );
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_whose_gateway_token_is_revoked_and_expired_while_it_runs_is_not_renewed_and_fails_with_the_gateways_401() {
    let f = fixture("task-agent-revoked", "261222-r3v0");
    let reading = sse_text("Reading the file.") + &sse_tool("call-1", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n";
    let (url, st) = expiring_gateway(vec![reading, report_body("done", "never reached")], 3, 0, Duration::from_secs(4)).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let issued = ctx.gateway.issue_for(&f.input.task, "demo", 3, Some("Cod")).await.unwrap();
    let lease = lease_for(&ctx, &issued, &f.input.task, 3, "Cod");
    let revoke = tokio::spawn({
        let gateway = ctx.gateway.clone();
        let events = st.events.clone();
        async move {
            for _ in 0..500 {
                if events.lock().unwrap().iter().any(|e| e == "chat:tok-1:0") {
                    assert_eq!(gateway.revoke("tok-1").await.unwrap(), "revoked");
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("the round's first call never reached the gateway");
        }
    });
    let out = tokio::time::timeout(Duration::from_secs(30), run_round_with_tools(&ctx, &f.input, lease.clone(), 1, None, |_| Vec::new()))
        .await.expect("the round ends").unwrap();
    revoke.await.unwrap();
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert_eq!(out.report["error"], r#"agent: http error 401: {"error":{"message":"token is unknown, revoked or expired","type":"gateway_error"}}"#);
    assert_eq!(out.report["cause"], json!(RoundCause::Agent));
    assert_eq!(st.issued.lock().unwrap().len(), 1, "a token the gateway revoked is not renewed, expired or not");
    let events = st.events.lock().unwrap().clone();
    assert_eq!(events, ["issue:tok-1".to_owned(), "chat:tok-1:0".to_owned(), "revoke:tok-1".to_owned(), "list".to_owned(), "chat:tok-1:401".to_owned()], "the second call found the token due, asked the gateway, was told it is gone, and presented it unchanged: {events:?}");
    assert_eq!(lease.ids(), ["tok-1"]);
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_whose_gateway_token_is_revoked_before_its_expiry_is_not_renewed_and_fails_with_the_gateways_401() {
    let f = fixture("task-agent-revoked", "261222-r3v1");
    let reading = sse_text("Reading the file.") + &sse_tool("call-1", "read", json!({"path": "calc.py"})) + "data: [DONE]\n\n";
    let (url, st) = expiring_gateway(vec![reading, report_body("done", "never reached")], 3_600, 0, Duration::from_secs(2)).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx };
    let issued = ctx.gateway.issue_for(&f.input.task, "demo", 3_600, Some("Cod")).await.unwrap();
    let lease = lease_for(&ctx, &issued, &f.input.task, 3_600, "Cod");
    let revoke = tokio::spawn({
        let gateway = ctx.gateway.clone();
        let events = st.events.clone();
        async move {
            for _ in 0..500 {
                if events.lock().unwrap().iter().any(|e| e == "chat:tok-1:0") {
                    assert_eq!(gateway.revoke("tok-1").await.unwrap(), "revoked");
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("the round's first call never reached the gateway");
        }
    });
    let out = tokio::time::timeout(Duration::from_secs(30), run_round_with_tools(&ctx, &f.input, lease.clone(), 1, None, |_| Vec::new()))
        .await.expect("the round ends").unwrap();
    revoke.await.unwrap();
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert_eq!(out.report["error"], r#"agent: http error 401: {"error":{"message":"token is unknown, revoked or expired","type":"gateway_error"}}"#);
    assert_eq!(out.report["cause"], json!(RoundCause::Agent));
    let events = st.events.lock().unwrap().clone();
    assert_eq!(events, ["issue:tok-1".to_owned(), "chat:tok-1:0".to_owned(), "revoke:tok-1".to_owned(), "chat:tok-1:401".to_owned()], "a token with time left is presented as it is, without asking the gateway; the gateway's 401 ends the round: {events:?}");
    assert_eq!(st.issued.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(f.d);
}
