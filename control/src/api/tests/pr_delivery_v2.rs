use super::pr_delivery::{
    PrFixture, create_local_commit, git, git_ok, make_remote_repo, new_task, pr_fixture,
};
use super::*;
use crate::pr_events::{
    MAX_PR_AUTO_ROUNDS, MAX_PR_LOG_TAIL_BYTES, manual_resume_pr_tracking, post_and_record_own_comment,
    pr_track_step_recorded, pr_comment_marker, replace_tracked_pr, sync_pr_branches_after_round,
};
use crate::pr_tracking::{github_auth_for_round, publish_task_prs};

fn row_with_pr(task_id: &str, num: i64) -> crate::store::PrTrackRow {
    crate::store::PrTrackRow {
        owner_kind: "task".to_owned(),
        owner_id: task_id.to_owned(),
        repo: "app".to_owned(),
        branch: format!("task/{task_id}"),
        jira: None,
        pr_number: num,
        url: format!("https://github.com/acme/app/pull/{num}"),
        base_branch: "main".to_owned(),
        last_head_sha: "sha".to_owned(),
        last_state: "OPEN".to_owned(),
        own_comment_ids: "[]".to_owned(),
        handled_review_ids: "[]".to_owned(),
        auto_rounds: 0,
        last_notified_key: String::new(),
        updated_at: crate::store::now(),
        title: "t".to_owned(),
        base_body: String::new(),
        body_linked: false,
        merge_commit: String::new(),
        ci_state: "SUCCESS".to_owned(),
        review_state: "APPROVED".to_owned(),
        merge_state: "CLEAN".to_owned(),
        last_event_key: String::new(),
    }
}

fn write_view(f: &PrFixture, num: i64, v: &Value) {
    std::fs::write(f.fake_state.join(format!("view_{num}.json")), serde_json::to_vec_pretty(v).unwrap()).unwrap();
}

fn base_view(num: i64, state: &str, head: &str) -> Value {
    json!({
        "number": num,
        "state": state,
        "title": format!("PR {num}"),
        "headRefOid": head,
        "mergeCommit": Value::Null,
        "mergeStateStatus": "CLEAN",
        "reviewDecision": "",
        "statusCheckRollup": []
    })
}

fn failing_checks(name: &str, run_id: i64) -> Value {
    json!([{ "name": name, "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": format!("https://github.com/acme/app/actions/runs/{run_id}/job/1") }])
}

fn view_log_count(f: &PrFixture, num: i64) -> usize {
    std::fs::read_to_string(f.fake_state.join("view.log")).unwrap_or_default().lines().filter(|l| l.trim() == num.to_string()).count()
}

fn source_message_count(store: &Store, session_id: &str, kind: &str) -> usize {
    store.session_messages(session_id).unwrap().into_iter().filter(|m| m.source.as_ref().and_then(|s| s.get("kind")).and_then(Value::as_str) == Some(kind)).count()
}

fn source_message_texts(store: &Store, session_id: &str, kind: &str) -> Vec<String> {
    store.session_messages(session_id).unwrap().into_iter().filter(|m| m.source.as_ref().and_then(|s| s.get("kind")).and_then(Value::as_str) == Some(kind)).map(|m| m.text).collect()
}

#[test]
fn pr_shell_github_auth_env_carries_token_and_host() {
    let auth = crate::types::GithubAuthIn { token_path: String::new(), host: "github.com".to_owned() };
    let env = sandbar_agent::sandbox::github_credential_env("tok-shell-abc", &auth.host);
    assert!(env.iter().any(|(k, v)| k == "GH_TOKEN" && v == "tok-shell-abc"));
    assert!(env.iter().any(|(k, v)| k == "GH_HOST" && v == "github.com"));
}

#[tokio::test]
async fn pr_ci_rework_event_key_mutex_slots_cap_and_manual_continue() {
    let mut bares = Vec::new();
    let f = pr_fixture("v2-ci-rework", false, &mut bares).await;
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    let t = crate::api::prepare_task(&f.store, new_task("pbot", "PR CI rework", vec!["app"], None)).unwrap();
    let task_id = t.row.id.clone();
    let branch = format!("task/{task_id}");
    let wt = PathBuf::from(&t.input.repos[0].worktree);
    create_local_commit(&wt, "app-ci.txt");
    let pub1 = publish_task_prs(&f.store, &task_id).unwrap();
    assert_eq!(pub1.status, "ok", "{}", pub1.detail);
    let pr = pub1.prs[0].clone();

    let pat_text = "fakepat-value-123";
    let mut log = String::new();
    for i in 0..4000 {
        log.push_str(&format!("line {i} noisy output with {pat_text} mixed\n"));
    }
    log.push_str("FINAL_ERROR_ASSERTION_NEEDS_FIX\n");
    std::fs::write(f.fake_state.join("log_555.txt"), &log).unwrap();

    let mut v = base_view(pr.pr_number, "OPEN", "head-a");
    v["statusCheckRollup"] = failing_checks("unit-tests", 555);
    write_view(&f, pr.pr_number, &v);

    let s1 = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert_eq!(s1.action, "rework", "{}", s1.detail);
    assert_eq!(s1.rework_kind, "auto");
    assert!(s1.prompt.contains(&pr.url));
    assert!(s1.prompt.contains("FINAL_ERROR_ASSERTION_NEEDS_FIX"));
    assert!(s1.prompt.contains("unit-tests"));
    assert!(!s1.prompt.contains(pat_text), "log token scrubbed from prompt");
    assert!(s1.prompt.len() <= MAX_PR_LOG_TAIL_BYTES, "prompt bounded by 64KB, got {}", s1.prompt.len());
    assert!(s1.prompt.contains(&format!("task/{task_id}")));
    assert!(s1.prompt.contains("gh pr merge") && s1.prompt.contains("gh pr approve"));

    let row1 = f.store.pr_tracks_for("task", &task_id).unwrap().remove(0);
    assert_eq!(row1.auto_rounds, 1);
    assert!(!row1.last_event_key.is_empty());

    let s_same = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert_eq!(s_same.action, "wait", "same event_key does not retrigger");
    assert_eq!(f.store.pr_tracks_for("task", &task_id).unwrap()[0].auto_rounds, 1);

    let mut v2 = base_view(pr.pr_number, "OPEN", "head-b");
    v2["statusCheckRollup"] = failing_checks("lint-check", 556);
    write_view(&f, pr.pr_number, &v2);
    let open_agent = f.store.start_activity(&task_id, "agent", Some(9)).unwrap();
    let s_busy = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert_eq!(s_busy.action, "wait", "running agent round blocks concurrent rework");
    assert_eq!(f.store.pr_tracks_for("task", &task_id).unwrap()[0].auto_rounds, 1);
    f.store.finish_activity(open_agent, 1.0, "green", None, None).unwrap();

    let s2 = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 3).unwrap();
    assert_eq!(s2.action, "rework");
    assert_eq!(f.store.pr_tracks_for("task", &task_id).unwrap()[0].auto_rounds, 2);

    create_local_commit(&wt, "after-round.txt");
    let local_sha = git(&f.ws.join("app"), &["rev-parse", &format!("refs/heads/{branch}")]);
    let sync1 = sync_pr_branches_after_round(&f.store, &task_id).unwrap();
    assert_eq!(sync1.pushed, vec!["app".to_owned()], "{:?}", sync1);
    let remote_sha = git(&f.d, &["--git-dir", &f.bare_app.to_string_lossy(), "rev-parse", &format!("refs/heads/{branch}")]);
    assert_eq!(remote_sha, local_sha, "unpushed new commit pushed to task branch");
    let sync2 = sync_pr_branches_after_round(&f.store, &task_id).unwrap();
    assert_eq!(sync2.already_synced, vec!["app".to_owned()], "already pushed branch not pushed again");
    assert!(sync2.pushed.is_empty());

    let ext_clone = f.d.join("ext-clone");
    git(&f.d, &["clone", "-q", &f.bare_app.to_string_lossy(), &ext_clone.to_string_lossy()]);
    git(&ext_clone, &["config", "user.email", "e@x"]);
    git(&ext_clone, &["config", "user.name", "e"]);
    git(&ext_clone, &["checkout", "-q", &branch]);
    create_local_commit(&ext_clone, "external.txt");
    git(&ext_clone, &["push", "-q", "origin", &branch]);
    let ext_remote_sha = git(&f.d, &["--git-dir", &f.bare_app.to_string_lossy(), "rev-parse", &format!("refs/heads/{branch}")]);
    create_local_commit(&wt, "local-diverged.txt");
    let nff = sync_pr_branches_after_round(&f.store, &task_id).unwrap();
    assert_eq!(nff.non_fast_forward, vec!["app".to_owned()], "diverged remote branch reports non-fast-forward: {:?}", nff);
    assert!(!nff.nff_prompt.is_empty() && nff.nff_prompt.contains("git fetch origin"));
    let remote_after_nff = git(&f.d, &["--git-dir", &f.bare_app.to_string_lossy(), "rev-parse", &format!("refs/heads/{branch}")]);
    assert_eq!(remote_after_nff, ext_remote_sha, "non-fast-forward never force-pushes over external commits");

    let all_acts = f.store.activities_of(&task_id).unwrap();
    assert!(all_acts.iter().all(|a| a.status.is_some()), "no hanging NULL status activity rows during pure tracking");
    assert_eq!(all_acts.iter().filter(|a| a.kind == "pr_poll").count(), 4);

    let other = crate::api::prepare_task(&f.store, new_task("pbot", "slot contender", vec!["app"], None)).unwrap();
    let cfg = crate::subscriptions::BotConfig { max_running_tasks: 1, ..Default::default() };
    let configs = std::collections::BTreeMap::from([("demo".to_owned(), cfg)]);
    struct QuietSink;
    #[async_trait::async_trait]
    impl crate::subscriptions::RoundSink for QuietSink {
        async fn is_busy(&self, _: &str) -> bool { false }
        async fn deliver(&self, _: &crate::store::SessionRow, _: String) -> Result<(), String> { Ok(()) }
        async fn write_line(&self, _: &crate::store::SessionRow, _: String) -> Result<(), String> { Ok(()) }
    }
    let slot = crate::subscriptions::check_round_slot(&f.store, &configs, &other.row.id, 1, &QuietSink).await.unwrap();
    assert!(slot.started && slot.running == 0, "pure PR tracking occupies no max_running_tasks slot: {slot:?}");
    f.store.close_round_slots(&other.row.id, "test-clean").unwrap();

    let mut at_cap = f.store.pr_tracks_for("task", &task_id).unwrap().remove(0);
    at_cap.auto_rounds = MAX_PR_AUTO_ROUNDS;
    f.store.upsert_pr_track(&at_cap).unwrap();
    let mut vcap = base_view(pr.pr_number, "OPEN", "head-cap");
    vcap["statusCheckRollup"] = failing_checks("cap-check", 557);
    write_view(&f, pr.pr_number, &vcap);
    for _ in 0..4 {
        let out = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 4).unwrap();
        assert_eq!(out.action, "wait");
    }
    assert_eq!(source_message_count(&f.store, "sess-pbot", "pr_auto_cap"), 1, "cap notification sent once per reason fingerprint");

    let resume = manual_resume_pr_tracking(&f.store, &task_id, Some("按人工意见再修一轮"), "manual-1").unwrap();
    assert!(resume.prompt.contains("按人工意见再修一轮"));
    assert!(resume.prompt.contains(&pr.url));
    let after_resume = f.store.pr_tracks_for("task", &task_id).unwrap().remove(0);
    assert_eq!(after_resume.auto_rounds, 0, "manual continue resets auto round budget");

    let mut vpost = base_view(pr.pr_number, "OPEN", "head-after-manual");
    vpost["statusCheckRollup"] = failing_checks("fresh-check", 558);
    write_view(&f, pr.pr_number, &vpost);
    let out_post = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 5).unwrap();
    assert_eq!(out_post.action, "rework", "auto tracking resumed after manual continue");

    let gh_auth = github_auth_for_round(&f.store, &f.home, "demo", Some("pbot"), &wt).unwrap();
    let tok = sandbar_agent::sandbox::read_github_token_file(Path::new(&gh_auth.token_path)).unwrap();
    let env = sandbar_agent::sandbox::github_credential_env(&tok, &gh_auth.host);
    assert!(env.iter().any(|(k, v)| k == "GH_TOKEN" && v == "fakepat-value-123"), "rework shell gets GH_TOKEN from PAT");
    let _ = bares;
}

#[tokio::test]
async fn pr_human_vs_bot_filter_conflict_title_and_rate_limit_safety() {
    let mut bares = Vec::new();
    let f = pr_fixture("v2-filter", false, &mut bares).await;
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    let t = crate::api::prepare_task(&f.store, new_task("pbot", "PR filter", vec!["app"], None)).unwrap();
    let task_id = t.row.id.clone();
    create_local_commit(&PathBuf::from(&t.input.repos[0].worktree), "work.txt");
    let pub1 = publish_task_prs(&f.store, &task_id).unwrap();
    let mut pr = pub1.prs[0].clone();

    let gh = crate::github::GhClient::for_repo(&f.home, &f.ws.join("app")).unwrap();
    let own_id = post_and_record_own_comment(&f.store, &gh, &mut pr, &task_id, "r1", "bot progress note").unwrap().unwrap();
    pr = f.store.pr_tracks_for("task", &task_id).unwrap().remove(0);
    assert!(pr.own_comment_ids.contains(&own_id.to_string()));
    let saved_body = std::fs::read_to_string(f.fake_state.join("comments").join(format!("{own_id}.txt"))).unwrap();
    assert!(saved_body.contains("<!-- sandbar-pr owner="));

    let agent_marker_only = 5001;
    let comments = json!([
        {"id": own_id, "body": "bot progress note", "user": {"login": "shared-login"}},
        {"id": agent_marker_only, "body": format!("agent note\n\n{}", pr_comment_marker(&task_id, "other-round")), "user": {"login": "shared-login"}}
    ]);
    std::fs::write(f.fake_state.join(format!("pr_{}_issue_comments.json", pr.pr_number)), serde_json::to_vec(&comments).unwrap()).unwrap();
    let review_only_handled = json!([
        {"id": 42, "state": "COMMENTED", "body": "review body already handled", "user": {"login": "shared-login"}}
    ]);
    std::fs::write(f.fake_state.join(format!("pr_{}_reviews.json", pr.pr_number)), serde_json::to_vec(&review_only_handled).unwrap()).unwrap();
    pr.handled_review_ids = json!([42]).to_string();
    f.store.upsert_pr_track(&pr).unwrap();

    let mut v = base_view(pr.pr_number, "OPEN", "h1");
    write_view(&f, pr.pr_number, &v);
    let s_own = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert_eq!(s_own.action, "wait", "own comments, marker comments and handled reviews do not trigger");

    let mut with_human = comments.as_array().unwrap().clone();
    with_human.push(json!({"id": 9001, "body": "Human asking for clearer error message", "user": {"login": "shared-login"}}));
    std::fs::write(f.fake_state.join(format!("pr_{}_issue_comments.json", pr.pr_number)), serde_json::to_vec(&with_human).unwrap()).unwrap();
    let s_human = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert_eq!(s_human.action, "rework", "same-login human comment is feedback, not filtered by login");
    assert!(s_human.prompt.contains("Human asking for clearer error message"));

    std::fs::write(f.fake_state.join(format!("pr_{}_issue_comments.json", pr.pr_number)), serde_json::to_vec(&comments).unwrap()).unwrap();
    let reviews_cr = json!([
        {"id": 43, "state": "CHANGES_REQUESTED", "body": "Please split the parser step", "user": {"login": "shared-login"}}
    ]);
    std::fs::write(f.fake_state.join(format!("pr_{}_reviews.json", pr.pr_number)), serde_json::to_vec(&reviews_cr).unwrap()).unwrap();
    v["reviewDecision"] = json!("CHANGES_REQUESTED");
    write_view(&f, pr.pr_number, &v);
    let s_cr = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert_eq!(s_cr.action, "rework");
    assert!(s_cr.prompt.contains("Please split the parser step"));

    std::fs::write(f.fake_state.join(format!("pr_{}_reviews.json", pr.pr_number)), "[]").unwrap();
    v["reviewDecision"] = json!("");
    v["mergeStateStatus"] = json!("DIRTY");
    write_view(&f, pr.pr_number, &v);
    let s_dirty = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert_eq!(s_dirty.action, "rework", "DIRTY merge state triggers conflict rework");
    assert!(s_dirty.prompt.contains("冲突"));

    v["mergeStateStatus"] = json!("CLEAN");
    v["title"] = json!("Human edited title stays");
    write_view(&f, pr.pr_number, &v);
    std::fs::write(f.fake_state.join("pr_tmp"), b"").unwrap();
    let _ = std::fs::remove_file(f.fake_state.join("pr_tmp"));
    let auto_before = f.store.pr_tracks_for("task", &task_id).unwrap()[0].auto_rounds;
    std::fs::write(f.fake_state.join("fail_api"), "1").unwrap();
    let fail = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2);
    assert!(fail.is_err(), "rate limited comments fetch fails poll instead of faking events");
    let after_fail_row = f.store.pr_tracks_for("task", &task_id).unwrap().remove(0);
    assert_eq!(after_fail_row.auto_rounds, auto_before);
    let last_poll = f.store.activities_of(&task_id).unwrap().into_iter().filter(|a| a.kind == "pr_poll").last().unwrap();
    assert_eq!(last_poll.status.as_deref(), Some("error"), "failed poll recorded as error row, never NULL");

    std::fs::remove_file(f.fake_state.join("fail_api")).unwrap();
    std::fs::write(f.fake_state.join("fail_api_once"), "2").unwrap();
    let before_calls = std::fs::read_to_string(f.fake_state.join("calls.log")).unwrap().lines().filter(|l| l.contains("/reviews")).count();
    let ok_after_retry = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert_eq!(ok_after_retry.action, "wait", "unchanged CLEAN state after retry triggers nothing new");
    let after_calls = std::fs::read_to_string(f.fake_state.join("calls.log")).unwrap().lines().filter(|l| l.contains("/reviews")).count();
    assert!(after_calls >= before_calls + 3, "502 retried twice then succeeded");
    assert!(!f.fake_state.join("edit_title.log").exists(), "poll never edits PR title back to template");
    assert_eq!(f.store.pr_tracks_for("task", &task_id).unwrap()[0].title, "Human edited title stays");

    let ids: Vec<String> = (0..800).map(|i| format!("task-{i}")).collect();
    for id in ids.iter().take(5) {
        f.store.upsert_pr_track(&row_with_pr(id, 900)).unwrap();
    }
    let before_q = f.store.pr_track_queries.load(std::sync::atomic::Ordering::Relaxed);
    let batch = f.store.pr_tracks_for_tasks(&ids).unwrap();
    let used_q = f.store.pr_track_queries.load(std::sync::atomic::Ordering::Relaxed) - before_q;
    assert_eq!(used_q, 1, "800 task ids fetched in one fixed batch query");
    assert_eq!(batch.len(), 5);
    let _ = git_ok;
}

#[tokio::test]
async fn pr_three_prs_partial_merge_close_pause_resume_replacement_and_landed_once() {
    let mut bares = Vec::new();
    let f = pr_fixture("v2-three", true, &mut bares).await;
    let bare_extra = make_remote_repo(&f.d, &f.ws, "extra");
    bares.push(bare_extra);
    let toml_path = f.ws.join("app").join("sandbar.project");
    let mut toml_txt = std::fs::read_to_string(&toml_path).unwrap();
    toml_txt.push_str("[[repositories]]\nid = \"extra\"\nbranch = \"main\"\nmode = \"fast-forward\"\n");
    std::fs::write(&toml_path, toml_txt).unwrap();
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();

    let t = crate::api::prepare_task(&f.store, new_task("pbot", "Three PR delivery", vec!["app", "kb", "extra"], None)).unwrap();
    let task_id = t.row.id.clone();
    for r in &t.input.repos {
        create_local_commit(&PathBuf::from(&r.worktree), &format!("{}.txt", r.id));
    }
    let pub1 = publish_task_prs(&f.store, &task_id).unwrap();
    assert_eq!(pub1.prs.len(), 3, "{}", pub1.detail);
    let nums: Vec<i64> = pub1.prs.iter().map(|p| p.pr_number).collect();
    for n in &nums {
        write_view(&f, *n, &base_view(*n, "OPEN", &format!("head-{n}")));
    }

    let landed_sub = crate::subscriptions::create(
        &f.store,
        &f.store.session("sess-pbot").unwrap().unwrap(),
        &crate::subscriptions::BotConfig::default(),
        chrono::Utc::now(),
        crate::subscriptions::CreateRequest {
            source: json!({"kind": "task"}),
            condition: json!({"event": "landed", "owned_only": true}),
            prompt: "landed check".to_owned(),
            created_by: "host".to_owned(),
            expires_at: None,
            once: false,
        },
    );
    assert!(landed_sub.is_ok(), "{landed_sub:?}");

    let mut va = base_view(nums[0], "MERGED", "head-a");
    va["mergeCommit"] = json!({"oid": "merge-sha-a"});
    write_view(&f, nums[0], &va);
    let vb = base_view(nums[1], "CLOSED", "head-b");
    write_view(&f, nums[1], &vb);
    write_view(&f, nums[2], &base_view(nums[2], "OPEN", "head-c"));

    let p1 = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert!(p1.paused_closed && !p1.all_merged, "{}", p1.detail);
    assert_eq!(p1.action, "wait");
    assert_eq!(source_message_count(&f.store, "sess-pbot", "pr_closed_unmerged"), 1);
    let close_texts = source_message_texts(&f.store, "sess-pbot", "pr_closed_unmerged");
    assert!(close_texts[0].contains("已合并 1 张 / 被关闭未合并 1 张 / 仍开放 1 张"), "{}", close_texts[0]);
    for u in pub1.prs.iter().map(|p| &p.url) {
        assert!(close_texts[0].contains(u));
    }

    let mut vc_fail = base_view(nums[2], "OPEN", "head-c");
    vc_fail["statusCheckRollup"] = failing_checks("other-ci", 777);
    write_view(&f, nums[2], &vc_fail);
    let open_a = view_log_count(&f, nums[0]);
    let open_b = view_log_count(&f, nums[1]);
    let open_c = view_log_count(&f, nums[2]);
    let p2 = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 2).unwrap();
    assert_eq!(p2.action, "wait", "auto rework on remaining OPEN PR paused after another PR closed unmerged");
    assert_eq!(view_log_count(&f, nums[2]), open_c + 1, "remaining OPEN PR state still polled while paused");
    assert_eq!(view_log_count(&f, nums[0]), open_a, "MERGED PR not polled again");
    assert_eq!(view_log_count(&f, nums[1]), open_b, "known CLOSED unmerged PR not polled again");
    assert_eq!(source_message_count(&f.store, "sess-pbot", "pr_closed_unmerged"), 1, "close notification never duplicated");

    manual_resume_pr_tracking(&f.store, &task_id, Some("继续处理剩余 PR"), "manual-2").unwrap();
    let p3 = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 3).unwrap();
    assert!(!p3.paused_closed, "manual continue resumes tracking of remaining OPEN PRs");
    assert_eq!(source_message_count(&f.store, "sess-pbot", "pr_closed_unmerged"), 1, "same close event still notified once after continue");

    let replacement_num = 109;
    let r_repo = f.store.pr_tracks_for("task", &task_id).unwrap().remove(1).repo.clone();
    let new_url = format!("https://github.com/acme/demo/pull/{replacement_num}");
    replace_tracked_pr(&f.store, &task_id, &r_repo, replacement_num, &new_url).unwrap();
    write_view(&f, replacement_num, &base_view(replacement_num, "OPEN", "head-new"));
    let p4 = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 3).unwrap();
    assert!(p4.paused_closed == false);
    assert_eq!(view_log_count(&f, replacement_num), 1, "replacement PR number tracked on next poll");

    let mut vnew = base_view(replacement_num, "MERGED", "head-new2");
    vnew["mergeCommit"] = json!({"oid": "merge-sha-b2"});
    write_view(&f, replacement_num, &vnew);
    let mut vc_m = base_view(nums[2], "MERGED", "head-c2");
    vc_m["mergeCommit"] = json!({"oid": "merge-sha-c"});
    write_view(&f, nums[2], &vc_m);
    let done1 = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 4).unwrap();
    assert!(done1.all_merged && done1.action == "close", "{:?}", done1);
    let done2 = pr_track_step_recorded(&f.store, &EventLog::new(), &task_id, 5).unwrap();
    assert!(done2.all_merged);
    let land_rows: Vec<_> = f.store.activities_of(&task_id).unwrap().into_iter().filter(|a| a.kind == "land" && a.status.as_deref() == Some("green")).collect();
    assert_eq!(land_rows.len(), 1, "exactly one green land row for PR delivery");
    let land_result: Value = land_rows[0].result.clone().unwrap_or(Value::Null);
    assert_eq!(land_result["delivery"], json!("pull_request"));

    struct CountSink(std::sync::Mutex<Vec<String>>);
    #[async_trait::async_trait]
    impl crate::subscriptions::RoundSink for CountSink {
        async fn is_busy(&self, _: &str) -> bool { false }
        async fn deliver(&self, _: &crate::store::SessionRow, text: String) -> Result<(), String> { self.0.lock().unwrap().push(text); Ok(()) }
        async fn write_line(&self, _: &crate::store::SessionRow, _: String) -> Result<(), String> { Ok(()) }
    }
    let sink = CountSink(std::sync::Mutex::new(Vec::new()));
    let now = chrono::Utc::now();
    let configs = std::collections::BTreeMap::from([("demo".to_owned(), crate::subscriptions::BotConfig { max_running_tasks: 100, ..Default::default() })]);
    let r1 = crate::subscriptions::tick(&f.store, now, &configs, &sink).await.unwrap();
    let r2 = crate::subscriptions::tick(&f.store, now + chrono::Duration::seconds(5), &configs, &sink).await.unwrap();
    assert_eq!((r1.fired, r2.fired), (1, 0), "landed subscription fired once: {r1:?} {r2:?}");
    assert_eq!(sink.0.lock().unwrap().len(), 1);

    let ctx = crate::activities::Ctx {
        store: f.store.clone(),
        events: EventLog::new(),
        gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"),
        gateway_proxy: String::new(),
        data_dir: f.home.clone(),
    };
    let close_out = crate::activities::perform_close(&ctx, crate::types::CloseIn {
        task: task_id.clone(),
        project: "demo".into(),
        workspace: f.ws.to_string_lossy().into_owned(),
        title: t.row.title.clone(),
        desc: t.row.desc.clone(),
        spec_files: Vec::new(),
        close_state: "completed".into(),
        reason: Some("delivered via GitHub pull requests".to_owned()),
        landed: done1.landed_pairs.clone(),
        history: json!({"kind": "local", "dir": f.d.join("history").to_string_lossy(), "run_dir": f.ws.join(".sandbar/runs").join(&task_id).join("run").to_string_lossy()}),
        token_ids: Vec::new(),
        rounds: 1,
        no_checks: false,
        actor: None,
        review_note: None,
    }).await.unwrap();
    assert_eq!(close_out.close_state, "completed", "{:?}", close_out.reason);
    assert_eq!(f.store.task(&task_id).unwrap().unwrap().close_state.as_deref(), Some("completed"));
    crate::subscriptions::tick(&f.store, now + chrono::Duration::seconds(10), &configs, &sink).await.unwrap();
    assert_eq!(sink.0.lock().unwrap().len(), 1, "landed subscription still once after close completed");
}

#[tokio::test]
async fn prs_api_list_detail_merge_ticket_and_single_batch_query() {
    let mut bares = Vec::new();
    let f = pr_fixture("v2-api-prs", true, &mut bares).await;
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    let t1 = crate::api::prepare_task(&f.store, new_task("pbot", "PR api one", vec!["app", "kb"], None)).unwrap();
    for r in &t1.input.repos {
        create_local_commit(&PathBuf::from(&r.worktree), &format!("{}.txt", r.id));
    }
    let pub1 = publish_task_prs(&f.store, &t1.row.id).unwrap();
    assert_eq!(pub1.prs.len(), 2);
    let t2 = crate::api::prepare_task(&f.store, new_task("offbot", "No PR task", vec!["app"], None)).unwrap();
    let mt = crate::api::prepare_task(&f.store, new_task("pbot", "Merge ticket", vec!["app"], None)).unwrap();
    let merge_id = mt.row.id.clone();
    {
        let conn = rusqlite::Connection::open(f.home.join("sandbar.db")).unwrap();
        conn.execute("UPDATE task SET workflow = ?1 WHERE id = ?2", rusqlite::params![crate::types::MERGE_WORKFLOW_NAME, merge_id]).unwrap();
    }
    let mut mrow = row_with_pr(&merge_id, 701);
    mrow.owner_kind = "merge".to_owned();
    mrow.repo = "kb".to_owned();
    mrow.url = "https://github.com/acme/kb/pull/701".to_owned();
    f.store.upsert_pr_track(&mrow).unwrap();

    let state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    let q0 = f.store.pr_track_queries.load(std::sync::atomic::Ordering::Relaxed);
    let listed = http.get(format!("{base}/v1/tasks")).send().await.unwrap();
    assert_eq!(listed.status(), reqwest::StatusCode::OK);
    let lv: Value = listed.json().await.unwrap();
    let delta = f.store.pr_track_queries.load(std::sync::atomic::Ordering::Relaxed) - q0;
    assert_eq!(delta, 1, "GET /v1/tasks performs one batched pr_tracks query, no N+1");

    let arr = lv.as_array().cloned().or_else(|| lv["tasks"].as_array().cloned()).unwrap_or_default();
    assert!(arr.len() >= 3);
    for item in &arr {
        assert!(item.get("prs").is_some_and(|p| p.is_array()), "every task object carries prs array: {item}");
    }
    let r1 = arr.iter().find(|x| x["id"] == t1.row.id).unwrap();
    assert_eq!(r1["prs"].as_array().unwrap().len(), 2);
    for p in r1["prs"].as_array().unwrap() {
        for k in ["repo", "number", "url", "state", "ci_state", "review_state", "merge_state"] {
            assert!(p.get(k).is_some(), "missing {k}");
        }
    }
    let r2 = arr.iter().find(|x| x["id"] == t2.row.id).unwrap();
    assert_eq!(r2["prs"], json!([]));
    let rm = arr.iter().find(|x| x["id"] == json!(merge_id)).unwrap();
    assert_eq!(rm["prs"].as_array().unwrap().len(), 1);
    assert_eq!(rm["prs"][0]["number"], json!(701));
    assert_eq!(rm["prs"][0]["repo"], json!("kb"));

    let dm: Value = http.get(format!("{base}/v1/tasks/{merge_id}")).send().await.unwrap().json().await.unwrap();
    assert_eq!(dm["prs"].as_array().unwrap().len(), 1);
    assert_eq!(dm["prs"][0]["number"], json!(701));
    let d2: Value = http.get(format!("{base}/v1/tasks/{}", t2.row.id)).send().await.unwrap().json().await.unwrap();
    assert_eq!(d2["prs"], json!([]));
}
