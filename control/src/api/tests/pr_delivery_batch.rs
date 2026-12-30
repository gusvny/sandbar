use super::*;
use super::pr_delivery::{PrFixture, git, git_ok, pr_fixture};
use crate::types::RepoTarget;
use crate::pr_tracking::{apply_task_jira_change, prs_json_for_task};

fn row_for(owner_kind: &str, owner_id: &str, repo: &str, branch: &str, number: i64, url: &str, head: &str) -> crate::store::PrTrackRow {
    crate::store::PrTrackRow {
        owner_kind: owner_kind.to_owned(),
        owner_id: owner_id.to_owned(),
        repo: repo.to_owned(),
        branch: branch.to_owned(),
        jira: None,
        pr_number: number,
        url: url.to_owned(),
        base_branch: "main".to_owned(),
        last_head_sha: head.to_owned(),
        last_state: "OPEN".to_owned(),
        own_comment_ids: "[]".to_owned(),
        handled_review_ids: "[]".to_owned(),
        auto_rounds: 0,
        last_notified_key: String::new(),
        updated_at: crate::store::now(),
        title: "Batch title".to_owned(),
        base_body: String::new(),
        body_linked: false,
        merge_commit: String::new(),
        ci_state: String::new(),
        review_state: String::new(),
        merge_state: String::new(),
        last_event_key: String::new(),
    }
}

fn insert_member(store: &Store, id: &str, title: &str, modified: &str, jira: Option<&str>) {
    let t = crate::store::TaskRow {
        id: id.to_owned(),
        project: "demo".into(),
        created_by: "session:sess-pbot".into(),
        owner: Some("pbot".into()),
        created_at: modified.to_owned(),
        tags: json!([]),
        title: title.to_owned(),
        desc: "member".into(),
        spec_files: json!([]),
        model_overrides: json!({}),
        workflow: "quickdev".into(),
        workflow_id: None,
        worktrees: json!([]),
        rounds: 1,
        close_state: Some("completed".into()),
        modified_at: modified.to_owned(),
        interrupts: 0,
        bases: json!({}),
    };
    store.insert_task(&t).unwrap();
    store.set_task_jira(id, jira).unwrap();
}

struct MergeSetup {
    f: PrFixture,
    merge_id: String,
    member1: String,
    member2: String,
    pinned: BTreeMap<String, String>,
}

async fn setup_merge(tag: &str, mode: &str, explicit_jira: Option<&str>) -> MergeSetup {
    let mut bares = Vec::new();
    let f = pr_fixture(tag, true, &mut bares).await;
    f.store.set_bot_delivery_mode("pbot", Some("demo"), mode).unwrap();
    let m1 = crate::ids::new_task_id();
    let m2 = crate::ids::new_task_id();
    let m3 = crate::ids::new_task_id();
    insert_member(&f.store, &m1, "first member", "2026-12-20T10:00:00Z", Some("INH-11"));
    insert_member(&f.store, &m2, "second member", "2026-12-21T10:00:00Z", Some("INH-22"));
    insert_member(&f.store, &m3, "third member without jira", "2026-12-22T10:00:00Z", None);

    for repo in ["app", "kb"] {
        let dir = f.ws.join(repo);
        git(&dir, &["branch", "bot/pbot", "main"]);
        let wt = f.d.join(format!("cand-{repo}"));
        let wts = wt.to_string_lossy().into_owned();
        git(&dir, &["worktree", "add", &wts, "bot/pbot"]);
        let line = format!("batch change for {repo}\n");
        std::fs::write(wt.join("batch.txt"), &line).unwrap();
        git(&wt, &["add", "batch.txt"]);
        git(&wt, &["commit", "-qm", &format!("ticket {m1}: app or kb batch part one")]);
        std::fs::write(wt.join("extra.txt"), format!("extra {repo}\n")).unwrap();
        git(&wt, &["add", "extra.txt"]);
        git(&wt, &["commit", "-qm", &format!("ticket {m2}: batch part two")]);
        git(&dir, &["worktree", "remove", "--force", &wts]);
        let head = git(&dir, &["rev-parse", "refs/heads/bot/pbot"]).trim().to_owned();
        f.store.upsert_pr_track(&row_for("task", &m1, repo, &format!("task/{m1}"), if repo == "app" { 11 } else { 12 }, &format!("https://github.com/acme/{repo}/pull/{m1}"), &head)).unwrap();
        let _ = line;
    }

    let api_state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let open = open_merge(&api_state, "demo", "pbot", Some("batch delivery title"), "pbot", explicit_jira).await;
    assert!(open.is_err(), "quiet state without temporal still stores the merge ticket");
    let merge = f.store.tasks(Some("demo"), None, 50).unwrap().into_iter().find(|t| t.workflow == crate::types::MERGE_WORKFLOW_NAME).unwrap();
    let merge_id = merge.id.clone();
    let mut pinned = BTreeMap::new();
    for repo in ["app", "kb"] {
        let dir = f.ws.join(repo);
        let tip = git(&dir, &["rev-parse", "refs/heads/bot/pbot"]).trim().to_owned();
        let base = git(&dir, &["rev-parse", "main"]).trim().to_owned();
        assert_ne!(tip, base);
        let first_commit = git(&dir, &["rev-parse", "refs/heads/bot/pbot~1"]).trim().to_owned();
        pinned.insert(repo.to_owned(), first_commit);
    }
    MergeSetup { f, merge_id, member1: m1, member2: m2, pinned }
}

fn repo_targets(f: &PrFixture, merge_id: &str) -> Vec<RepoTarget> {
    ["app", "kb"].into_iter().map(|repo| RepoTarget {
        id: repo.to_owned(),
        branch: "main".to_owned(),
        mode: "fast-forward".to_owned(),
        base_commit: git(&f.ws.join(repo), &["rev-parse", "origin/main"]).trim().to_owned(),
        worktree: f.d.join("merge-batch-parent").join(format!("{merge_id}-{repo}")).to_string_lossy().into_owned(),
    }).collect()
}

#[tokio::test]
async fn merge_pr_batch_publish_pins_commit_opens_prs_and_inherits_jira_and_exposes_prs() {
    let s = setup_merge("pr3-batch-publish", "merge-pr", None).await;
    let f = &s.f;
    assert_eq!(f.store.task_jira(&s.merge_id).unwrap().as_deref(), Some("INH-22"), "omitted jira inherits from the most recently modified landed member with a non-empty jira");
    assert_eq!(f.store.task_delivery_mode(&s.merge_id).unwrap().as_deref(), Some("merge-pr"));
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "off").unwrap();

    let local_main_before = git(&f.ws.join("app"), &["rev-parse", "main"]).trim().to_owned();
    let in_local_main_before = git(&f.ws.join("app"), &["rev-parse", "HEAD"]).trim().to_owned();
    let bot_tip = git(&f.ws.join("app"), &["rev-parse", "refs/heads/bot/pbot"]).trim().to_owned();

    let in1 = crate::pr_batch::MergeBatchPublishIn { task: s.merge_id.clone(), commits: s.pinned.clone(), base_branches: BTreeMap::from([("app".into(), "main".into()), ("kb".into(), "main".into())]) };
    let out1 = crate::pr_batch::publish_merge_batch_prs(&f.store, &in1).unwrap();
    assert!(out1.enabled && out1.status == "ok", "{out1:?}");
    assert_eq!(out1.prs.len(), 2);
    for r in &out1.prs {
        assert_eq!(r.owner_kind, "merge");
        assert_eq!(r.owner_id, s.merge_id);
        assert_eq!(r.branch, format!("pr-batch/{}", s.merge_id));
        assert_eq!(r.base_branch, "main");
        assert_eq!(r.jira.as_deref(), Some("INH-22"));
        assert!(r.title.starts_with("INH-22 "));
        let dir = f.ws.join(&r.repo);
        let remote_sha = git(&dir, &["ls-remote", "origin", &format!("refs/heads/{}", r.branch)]).split_whitespace().next().unwrap_or("").to_owned();
        assert_eq!(remote_sha, s.pinned[&r.repo], "remote batch branch points to pinned commit, not current bot branch tip");
        assert_ne!(remote_sha, bot_tip);
    }
    assert_eq!(git(&f.ws.join("app"), &["rev-parse", "main"]).trim(), local_main_before);
    assert_eq!(git(&f.ws.join("app"), &["rev-parse", "HEAD"]).trim(), in_local_main_before);
    assert_eq!(git(&f.ws.join("app"), &["rev-parse", "origin/main"]).trim(), local_main_before);
    assert_eq!(std::fs::read_to_string(f.fake_state.join("create_count")).unwrap().trim(), "2");

    for r in &out1.prs {
        let body = std::fs::read_to_string(f.fake_state.join("prs").join(format!("pr_{}_body", r.pr_number))).unwrap();
        assert!(body.contains(&s.member1) && body.contains(&s.member2), "{body}");
        assert!(body.contains("https://github.com/acme/app/pull/") || body.contains("https://github.com/acme/kb/pull/"), "{body}");
        assert!(body.contains("<!-- sandbar-pr owner="), "{body}");
        assert!(body.contains("pr-batch/"), "{body}");
        for sibling in &out1.prs {
            if sibling.pr_number != r.pr_number {
                assert!(body.contains(&sibling.url), "sibling link missing in {body}");
            }
        }
    }

    let again = crate::pr_batch::publish_merge_batch_prs(&f.store, &in1).unwrap();
    assert_eq!(again.status, "ok");
    assert_eq!(std::fs::read_to_string(f.fake_state.join("create_count")).unwrap().trim(), "2", "idempotent publish reuses open PRs");

    let detail: Value = prs_json_for_task(&f.store, &s.merge_id);
    assert_eq!(detail.as_array().map(Vec::len), Some(2), "merge ticket prs_json_for_task returns batch PRs: {detail}");
    let api_state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let mv = merge_view(&api_state, &f.store.task(&s.merge_id).unwrap().unwrap()).await;
    assert_eq!(mv["prs"].as_array().map(Vec::len), Some(2), "merge_view includes batch PRs: {mv}");

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router(api_state)).await.unwrap() });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let got: Value = http.get(format!("{addr}/v1/tasks/{}", s.merge_id)).send().await.unwrap().json().await.unwrap();
    assert_eq!(got["prs"].as_array().map(Vec::len), Some(2), "GET /v1/tasks/{{id}} prs non-empty for merge ticket: {got}");
    let list: Value = http.get(format!("{addr}/v1/tasks?project=demo")).send().await.unwrap().json().await.unwrap();
    let items = list.as_array().cloned().or_else(|| list["tasks"].as_array().cloned()).unwrap_or_default();
    let in_list = items.iter().find(|t| t["id"].as_str() == Some(s.merge_id.as_str())).unwrap();
    assert_eq!(in_list["prs"].as_array().map(Vec::len), Some(2), "list endpoint includes merge ticket prs");

    let titles_before = std::fs::read_to_string(f.fake_state.join("edit_title.log")).unwrap_or_default().lines().count();
    apply_task_jira_change(&f.store, &s.merge_id, Some("FIX-77".to_owned())).unwrap();
    assert_eq!(f.store.task_jira(&s.merge_id).unwrap().as_deref(), Some("FIX-77"));
    for r in &out1.prs {
        let t = std::fs::read_to_string(f.fake_state.join("prs").join(format!("pr_{}_title", r.pr_number))).unwrap();
        assert_eq!(t, format!("FIX-77 batch delivery title"), "merge pr title retitled: {t}");
    }
    assert_eq!(std::fs::read_to_string(f.fake_state.join("edit_title.log")).unwrap().lines().count(), titles_before + 2);
}

#[tokio::test]
async fn merge_pr_explicit_jira_validated_and_batch_publish_skips_no_diff_repo() {
    let s = setup_merge("pr3-batch-explicit-jira", "merge-pr", Some("EXP-5")).await;
    let f = &s.f;
    assert_eq!(f.store.task_jira(&s.merge_id).unwrap().as_deref(), Some("EXP-5"));
    let api_state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let bad = open_merge(&api_state, "demo", "pbot", None, "pbot", Some("not-a-key")).await.unwrap_err();
    assert_eq!((bad.status, bad.code), (StatusCode::BAD_REQUEST, "task-refused"));
    let kb_main = git(&f.ws.join("kb"), &["rev-parse", "origin/main"]).trim().to_owned();
    let mut commits = s.pinned.clone();
    commits.insert("kb".into(), kb_main);
    let out = crate::pr_batch::publish_merge_batch_prs(&f.store, &crate::pr_batch::MergeBatchPublishIn {
        task: s.merge_id.clone(), commits, base_branches: BTreeMap::from([("app".into(), "main".into()), ("kb".into(), "main".into())]),
    }).unwrap();
    assert_eq!(out.status, "ok");
    assert_eq!(out.prs.len(), 1, "no-diff repository gets no empty PR");
    assert_eq!(out.prs[0].repo, "app");
    assert!(out.prs[0].title.starts_with("EXP-5 "));
}

#[tokio::test]
async fn merge_pr_rework_pushes_batch_branch_and_squash_merge_cleans_remote_and_aligns_bot_branch() {
    let s = setup_merge("pr3-batch-track-align", "merge-pr", Some("TRK-9")).await;
    let f = &s.f;
    let in1 = crate::pr_batch::MergeBatchPublishIn { task: s.merge_id.clone(), commits: s.pinned.clone(), base_branches: BTreeMap::from([("app".into(), "main".into()), ("kb".into(), "main".into())]) };
    let pub_out = crate::pr_batch::publish_merge_batch_prs(&f.store, &in1).unwrap();
    assert_eq!(pub_out.status, "ok");
    let branch = format!("pr-batch/{}", s.merge_id);
    let events = crate::events::EventLog::new();

    for r in &pub_out.prs {
        let head = git(&f.ws.join(&r.repo), &["ls-remote", "origin", &format!("refs/heads/{branch}")]).split_whitespace().next().unwrap_or("").to_owned();
        std::fs::write(f.fake_state.join(format!("view_{}.json", r.pr_number)), json!({
            "number": r.pr_number, "state": "OPEN", "title": r.title, "headRefOid": head, "mergeStateStatus": "CLEAN",
            "mergeable": "MERGEABLE", "reviewDecision": "APPROVED",
            "statusCheckRollup": [{"name": "ci-gate", "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": "https://github.com/acme/demo/actions/runs/9001"}]
        }).to_string()).unwrap();
    }

    let step1 = crate::pr_events::pr_track_step_recorded_for(&f.store, &events, "merge", &s.merge_id, 1).unwrap();
    assert_eq!(step1.action, "rework", "CI red on batch PR triggers rework: {step1:?}");
    assert!(step1.prompt.contains(&branch) && step1.prompt.contains("gh pr merge"));
    assert!(f.store.task(&s.merge_id).unwrap().unwrap().close_state.is_none(), "merge ticket stays open while tracking");

    let targets = repo_targets(f, &s.merge_id);
    let map = crate::pr_batch::prepare_batch_worktrees(&f.store, &crate::pr_batch::BatchWorktreesIn { task: s.merge_id.clone(), repos: targets.clone() }).unwrap();
    assert_eq!(map.len(), 2);
    for repo in ["app", "kb"] {
        let wt = PathBuf::from(&map[repo]);
        assert_eq!(git(&wt, &["branch", "--show-current"]).trim(), branch);
        assert_ne!(wt, PathBuf::from(&targets.iter().find(|t| t.id == repo).unwrap().worktree), "batch rework worktree is separate from candidate worktree");
        std::fs::write(wt.join("agent-fix.txt"), format!("fix in batch for {repo}\n")).unwrap();
        git(&wt, &["add", "agent-fix.txt"]);
        git(&wt, &["commit", "-qm", "agent batch PR rework fix"]);
    }
    let bot_before_sync = git(&f.ws.join("app"), &["rev-parse", "refs/heads/bot/pbot"]).trim().to_owned();
    let main_before_sync = git(&f.ws.join("app"), &["rev-parse", "origin/main"]).trim().to_owned();
    let sync = crate::pr_events::sync_pr_branches_after_round_for(&f.store, "merge", &s.merge_id).unwrap();
    assert_eq!(sync.pushed.len(), 2, "after-round sync pushes batch branches: {sync:?}");
    assert!(sync.non_fast_forward.is_empty(), "{sync:?}");
    for repo in ["app", "kb"] {
        let remote_branch = git(&f.ws.join(repo), &["ls-remote", "origin", &format!("refs/heads/{branch}")]).split_whitespace().next().unwrap_or("").to_owned();
        let local_branch = git(&f.ws.join(repo), &["rev-parse", &format!("refs/heads/{branch}")]).trim().to_owned();
        assert_eq!(remote_branch, local_branch, "batch branch push landed");
        assert_ne!(remote_branch, s.pinned[repo]);
    }
    assert_eq!(git(&f.ws.join("app"), &["rev-parse", "refs/heads/bot/pbot"]).trim(), bot_before_sync, "local bot branch untouched by rework push");
    assert_eq!(git(&f.ws.join("app"), &["rev-parse", "origin/main"]).trim(), main_before_sync, "origin main untouched");

    let nff_clone = f.d.join("nff-external");
    git(&f.d, &["clone", "-q", &f.bare_app.to_string_lossy(), &nff_clone.to_string_lossy()]);
    git(&nff_clone, &["checkout", "-q", &branch]);
    std::fs::write(nff_clone.join("external.txt"), "external author commit\n").unwrap();
    git(&nff_clone, &["add", "external.txt"]);
    git(&nff_clone, &["commit", "-qm", "external commit on batch branch"]);
    git(&nff_clone, &["push", "-q", "origin", &branch]);
    let sync_nff = crate::pr_events::sync_pr_branches_after_round_for(&f.store, "merge", &s.merge_id).unwrap();
    assert!(sync_nff.non_fast_forward.iter().any(|r| r == "app"), "non-fast-forward reported without force push: {sync_nff:?}");

    let kb_dir = f.ws.join("kb");
    let bot_f2_tip = {
        let wt = f.d.join("kb-f2-worktree");
        let wts = wt.to_string_lossy().into_owned();
        git(&kb_dir, &["worktree", "add", &wts, "bot/pbot"]);
        std::fs::write(wt.join("F2-kept.txt"), "new local feature F2 after pin\n").unwrap();
        git(&wt, &["add", "F2-kept.txt"]);
        git(&wt, &["commit", "-qm", "F2 local feature after pin"]);
        let sha = git(&wt, &["rev-parse", "HEAD"]).trim().to_owned();
        git(&kb_dir, &["worktree", "remove", "--force", &wts]);
        sha
    };

    let mut squash_shas = BTreeMap::new();
    for repo in ["app", "kb"] {
        let bare = if repo == "app" { &f.bare_app } else { &f.bare_kb };
        let sq_dir = f.d.join(format!("sq-work-{repo}"));
        git(&f.d, &["clone", "-q", &bare.to_string_lossy(), &sq_dir.to_string_lossy()]);
        std::fs::write(sq_dir.join("batch.txt"), format!("batch change for {repo}\n")).unwrap();
        std::fs::write(sq_dir.join("extra.txt"), format!("extra {repo}\n")).unwrap();
        git(&sq_dir, &["add", "."]);
        git(&sq_dir, &["-c", "user.name=squasher", "-c", "user.email=s@x", "commit", "-qm", "GitHub squash merge of batch PR"]);
        git(&sq_dir, &["push", "-q", "origin", "main"]);
        let sha = git(&sq_dir, &["rev-parse", "HEAD"]).trim().to_owned();
        squash_shas.insert(repo.to_owned(), sha);
    }

    let rows_after = f.store.pr_tracks_for("merge", &s.merge_id).unwrap();
    for r in &rows_after {
        let remote_branch_head = git(&f.ws.join(&r.repo), &["ls-remote", "origin", &format!("refs/heads/{branch}")]).split_whitespace().next().unwrap_or("").to_owned();
        std::fs::write(f.fake_state.join(format!("view_{}.json", r.pr_number)), json!({
            "number": r.pr_number, "state": "MERGED", "title": r.title, "headRefOid": remote_branch_head,
            "mergeCommit": {"oid": squash_shas[&r.repo]}, "mergeStateStatus": "CLEAN", "reviewDecision": "APPROVED", "statusCheckRollup": []
        }).to_string()).unwrap();
    }

    let step2 = crate::pr_events::pr_track_step_recorded_for(&f.store, &events, "merge", &s.merge_id, 2).unwrap();
    assert!(step2.all_merged && step2.action == "close", "all batch PRs MERGED closes owner step: {step2:?}");
    assert_eq!(step2.landed_pairs.len(), 2);
    let land_rows: Vec<_> = f.store.activities_of(&s.merge_id).unwrap().into_iter().filter(|a| a.kind == "land" && a.status.as_deref() == Some("green")).collect();
    assert_eq!(land_rows.len(), 1, "land activity emitted exactly once");
    assert!(f.store.task(&s.merge_id).unwrap().unwrap().close_state.is_none());

    let main_heads_before: BTreeMap<String, String> = ["app", "kb"].into_iter().map(|repo| (repo.to_owned(), git(&f.ws.join(repo), &["rev-parse", "HEAD"]).trim().to_owned())).collect();
    let main_status_before: BTreeMap<String, String> = ["app", "kb"].into_iter().map(|repo| (repo.to_owned(), git(&f.ws.join(repo), &["status", "--porcelain"]))).collect();

    let clean = crate::pr_batch::cleanup_remote_pr_branches(&f.store, &crate::pr_batch::RemoteCleanupIn { task: s.merge_id.clone(), owner_kind: "merge".into() });
    assert!(clean.deleted.len() >= 1, "{clean:?}");
    for repo in ["app", "kb"] {
        let remote_exists = git(&f.ws.join(repo), &["ls-remote", "origin", &format!("refs/heads/{branch}")]).trim().is_empty();
        assert!(remote_exists, "remote batch branch deleted for {repo}");
    }

    let align = crate::pr_batch::align_bot_branch_after_merge(&f.store, &crate::pr_batch::BotAlignIn { task: s.merge_id.clone(), branch: "bot/pbot".into(), repos: vec!["app".into(), "kb".into()] });
    assert_eq!(align.aligned.len(), 2, "both bot branches aligned: {align:?}");
    assert!(align.warnings.is_empty(), "no alignment warnings: {align:?}");

    for repo in ["app", "kb"] {
        let dir = f.ws.join(repo);
        let bot_ref = format!("refs/heads/bot/pbot");
        assert!(git_ok(&dir, &["merge-base", "--is-ancestor", "origin/main", &bot_ref]), "origin/main is ancestor of bot branch for {repo}");
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]).trim(), main_heads_before[repo], "main checkout HEAD unchanged");
        assert_eq!(git(&dir, &["status", "--porcelain"]), main_status_before[repo], "main checkout worktree unchanged");
    }
    assert_eq!(git(&f.ws.join("app"), &["diff", "refs/heads/bot/pbot", "origin/main"]).trim(), "", "squashed bot branch has no residual diff to origin/main");
    assert!(git_ok(&f.ws.join("kb"), &["merge-base", "--is-ancestor", &bot_f2_tip, "refs/heads/bot/pbot"]), "post-pin F2 commit kept on bot branch");
    assert!(git(&f.ws.join("kb"), &["diff", "--name-only", "refs/heads/bot/pbot", "origin/main"]).lines().any(|l| l.trim() == "F2-kept.txt"), "only F2 differs from origin/main after align");
}

#[tokio::test]
async fn task_pr_merge_refused_and_mid_track_mode_off_keeps_credentials_and_task_cleanup() {
    let mut bares = Vec::new();
    let f = pr_fixture("pr3-task-pr-rules", false, &mut bares).await;
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    let api_state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let state_for_server = api_state.clone();
    tokio::spawn(async move { axum::serve(listener, router(state_for_server)).await.unwrap() });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let resp = http.post(format!("{addr}/v1/merges")).json(&json!({"project": "demo", "owner": "pbot"})).send().await.unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::CONFLICT);
    let text = resp.text().await.unwrap();
    assert!(text.contains("merge-refused") && text.contains("delivery_mode=task-pr"), "task-pr API refusal body: {text}");

    let explicit = open_merge(&api_state, "demo", "pbot", None, "pbot", None).await.unwrap_err();
    assert_eq!(explicit.status, StatusCode::CONFLICT);
    assert_eq!(explicit.code, "merge-refused");

    let task_id = crate::ids::new_task_id();
    insert_member(&f.store, &task_id, "task pr task", "2026-12-24T10:00:00Z", None);
    f.store.set_worktrees(&task_id, &[json!({"repo": "app", "branch": format!("task/{task_id}"), "base_commit": "abc", "commit": null})]).unwrap();
    let wt = f.d.join("auth-worktree");
    std::fs::create_dir_all(&wt).unwrap();
    assert!(crate::pr_tracking::github_auth_for_task_round(&f.store, &f.home, "demo", Some(&task_id), Some("pbot"), &wt).is_some());
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "off").unwrap();
    assert!(crate::pr_tracking::github_auth_for_task_round(&f.store, &f.home, "demo", Some(&task_id), Some("pbot"), &wt).is_some(), "pinned task branch still gets credentials after bot switched off");
    f.store.upsert_pr_track(&row_for("task", &task_id, "app", &format!("task/{task_id}"), 55, "https://github.com/acme/app/pull/55", "deadbeef")).unwrap();
    assert!(crate::pr_tracking::github_auth_for_task_round(&f.store, &f.home, "demo", Some(&task_id), Some("pbot"), &wt).is_some(), "tracked task still gets credentials after bot switched off");

    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    let merge_id = {
        let m = crate::ids::new_task_id();
        insert_member(&f.store, &m, "merge pin", "2026-12-24T11:00:00Z", None);
        f.store.set_task_delivery_mode(&m, "merge-pr").unwrap();
        m
    };
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "off").unwrap();
    assert!(crate::pr_tracking::github_auth_for_task_round(&f.store, &f.home, "demo", Some(&merge_id), Some("pbot"), &wt).is_some(), "pinned merge-pr ticket keeps credentials");

    let branch = format!("task/{task_id}");
    let dir = f.ws.join("app");
    let cand_wt = f.d.join("task-branch-push-wt");
    let cw = cand_wt.to_string_lossy().into_owned();
    git(&dir, &["worktree", "add", "-b", &branch, &cw, "origin/main"]);
    std::fs::write(cand_wt.join("tp.txt"), "task pr\n").unwrap();
    git(&cand_wt, &["add", "tp.txt"]);
    git(&cand_wt, &["commit", "-qm", "task pr commit"]);
    git(&dir, &["worktree", "remove", "--force", &cw]);
    let gh = crate::github::GhClient::for_repo(&f.home, &dir).unwrap();
    gh.push_branch(&branch).unwrap();
    assert!(gh.remote_branch_sha(&branch).unwrap().is_some());
    let mut r = row_for("task", &task_id, "app", &branch, 55, "https://github.com/acme/app/pull/55", "deadbeef");
    f.store.upsert_pr_track(&r).unwrap();
    r.last_state = "MERGED".into();
    f.store.upsert_pr_track(&r).unwrap();
    let clean = crate::pr_batch::cleanup_remote_pr_branches(&f.store, &crate::pr_batch::RemoteCleanupIn { task: task_id.clone(), owner_kind: "task".into() });
    assert!(clean.deleted.contains(&format!("app:{branch}")), "{clean:?}");
    assert!(gh.remote_branch_sha(&branch).unwrap().is_none(), "task branch deleted on task-pr completion");
}
