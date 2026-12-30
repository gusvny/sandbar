    use super::*;

    async fn served(state: Arc<ApiState>) -> String {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        base
    }

    #[tokio::test]
    async fn the_settings_are_served_off_by_default_kept_over_the_api_and_refused_by_name() {
        let d = crate::test_dir("api-settings");
        let store = Store::open(&d.join("home")).unwrap();
        let state = a_quiet_api_state(&d, store.clone()).await;
        let base = served(state).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let served = http.get(format!("{base}/v1/settings")).send().await.unwrap();
        assert_eq!(served.status(), StatusCode::OK);
        assert_eq!(served.json::<Value>().await.unwrap(), json!({"bot_auto_reopen": false, "bot_reopen_at_tokens": 75000, "auto_approve_merges": false}), "off and half the session budget until a person changes them: the merge approval too stays a person's");
        let kept = http.patch(format!("{base}/v1/settings")).json(&json!({"bot_auto_reopen": true, "bot_reopen_at_tokens": 60_000})).send().await.unwrap();
        assert_eq!(kept.status(), StatusCode::OK);
        assert_eq!(kept.json::<Value>().await.unwrap(), json!({"bot_auto_reopen": true, "bot_reopen_at_tokens": 60000, "auto_approve_merges": false}), "the answer is the settings as kept");
        let same = http.patch(format!("{base}/v1/settings")).json(&json!({"bot_reopen_at_tokens": 60_000})).send().await.unwrap();
        assert_eq!(same.status(), StatusCode::OK);
        assert_eq!(same.json::<Value>().await.unwrap()["bot_auto_reopen"], json!(true), "a patch changes only what it names");
        assert_eq!(http.get(format!("{base}/v1/settings")).send().await.unwrap().json::<Value>().await.unwrap()["bot_auto_reopen"], json!(true), "what was kept is served again");
        assert_eq!(crate::settings::Settings::load(&store), crate::settings::Settings { bot_auto_reopen: true, bot_reopen_at_tokens: 60_000, ..crate::settings::Settings::default() }, "and the scheduler reads the same rows");
        for (patch, said) in [
            (json!({"bot_auto_reopen": "yes"}), "must be true or false"),
            (json!({"bot_reopen_at_tokens": 0}), "must be an integer from 1 to"),
            (json!({"bot_reopen_at_tokens": 7.5}), "must be an integer from 1 to"),
            (json!({"bot_reopen": true}), "unknown setting \"bot_reopen\""),
            (json!({"auto_approve_merges": "true"}), "auto_approve_merges must be true or false"),
            (json!([true]), "must be an object"),
        ] {
            let refused = http.patch(format!("{base}/v1/settings")).json(&patch).send().await.unwrap();
            assert_eq!(refused.status(), StatusCode::BAD_REQUEST, "{patch}");
            let v = refused.json::<Value>().await.unwrap();
            assert_eq!(v["error"], "settings-refused", "{patch}: {v}");
            assert!(v["message"].as_str().unwrap().contains(said), "{patch}: {v}");
        }
        assert_eq!(http.get(format!("{base}/v1/settings")).send().await.unwrap().json::<Value>().await.unwrap(), json!({"bot_auto_reopen": true, "bot_reopen_at_tokens": 60000, "auto_approve_merges": false}), "a refused patch kept nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn the_settings_are_a_person_s_to_change_a_bot_actor_is_refused_by_name_and_a_bot_still_cannot_approve_a_merge_ticket_once_the_setting_is_on() {
        let d = crate::test_dir("api-settings-person");
        let store = Store::open(&d.join("home")).unwrap();
        store.insert_task(&TaskRow { owner: Some("nightwatch".into()), created_by: "nightwatch".into(), ..merge_ticket_row("261222-mErG") }).unwrap();
        let state = a_quiet_api_state(&d, store.clone()).await;
        let base = served(state).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        for actor in ["nightwatch", "some-other-bot", "auto_approve_merges"] {
            let refused = http.patch(format!("{base}/v1/settings")).header("x-sandbar-actor", actor).json(&json!({"auto_approve_merges": true})).send().await.unwrap();
            assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{actor}");
            let v = refused.json::<Value>().await.unwrap();
            assert_eq!(v["error"], "settings-need-a-person", "{actor}: {v}");
            assert!(v["message"].as_str().unwrap().contains("the settings are a person's to change"), "{actor}: {v}");
        }
        assert!(!crate::settings::Settings::load(&store).auto_approve_merges, "nothing was kept from a bot's patch: a bot session cannot turn the setting on");
        let kept = http.patch(format!("{base}/v1/settings")).json(&json!({"auto_approve_merges": true})).send().await.unwrap();
        assert_eq!((kept.status(), kept.json::<Value>().await.unwrap()["auto_approve_merges"].clone()), (StatusCode::OK, json!(true)), "with no actor header the caller is a person");
        let as_host = http.patch(format!("{base}/v1/settings")).header("x-sandbar-actor", "host").json(&json!({"auto_approve_merges": true})).send().await.unwrap();
        assert_eq!(as_host.status(), StatusCode::OK, "host by name is a person too");
        assert!(crate::settings::Settings::load(&store).auto_approve_merges, "the person's setting is kept");

        let approve = http.post(format!("{base}/v1/tasks/261222-mErG/approve")).header("x-sandbar-actor", "nightwatch").send().await.unwrap();
        assert_eq!(approve.status(), StatusCode::FORBIDDEN, "the setting is the control plane's to act on, never a bot's approve");
        let v = approve.json::<Value>().await.unwrap();
        assert_eq!(v["error"], "merge-ticket-needs-a-person", "{v}");
        assert_eq!(store.activities_of("261222-mErG").unwrap().iter().filter(|a| a.kind == "approval").count(), 0, "and no approval row was written");
        let _ = std::fs::remove_dir_all(&d);
    }
