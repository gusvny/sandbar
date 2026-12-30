use super::*;
use crate::api::diff::DiffQuery;
use crate::git_reads::git_runs_in;

fn a_poll_later(now: std::time::Instant, polls: u32) -> std::time::Instant {
    now + polls * BOT_WORK_TTL + std::time::Duration::from_secs(polls as u64)
}

async fn the_windows_poll(state: &Arc<ApiState>, task: &str, now: std::time::Instant) -> (Value, Value) {
    list_tasks(State(state.clone()), Query(ListQuery { project: Some("demo".into()), state: None, tags: None, limit: Some(100) })).await;
    let work = bot_work_value(state, "demo", "nightwatch", now).await;
    let detail = response_json(get_task(State(state.clone()), AxumPath(task.to_owned())).await).await;
    let diff = get_diff(State(state.clone()), AxumPath(task.to_owned()), Query(DiffQuery { repo: Some("app".into()), path: None })).await;
    assert_eq!(diff.status(), StatusCode::OK, "the diff of the shown task's worktree answers: {}", response_json(diff).await);
    (work, detail)
}

async fn a_worktree_task(f: &RoundFixture, id: &str) -> PathBuf {
    let base = crate::project::git(&f.repo, &["rev-parse", "HEAD"]).unwrap();
    let wt = crate::types::task_worktree_dir(&f.repo.parent().unwrap().join(".sandbar/runs").join(id), id, "app");
    crate::worktrees::create(&f.repo, &wt, &base).unwrap();
    let mut row = an_owner_task(id, Some("nightwatch"), None, "quickdev");
    row.worktrees = json!([{"repo": "app", "branch": "bot/nightwatch", "base_commit": base, "commit": null}]);
    f.store.blocking().insert_task(&row).await.unwrap();
    wt
}

#[tokio::test]
async fn a_quiet_project_polled_twice_runs_git_only_the_first_time() {
    let f = round_fixture("api-quiet-polls");
    a_bot_session(&f.store, "demo", "nightwatch", "261221-b0t1");
    let wt = a_worktree_task(&f, "261221-quI1").await;
    let state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let now = std::time::Instant::now();
    let (first_work, first_detail) = the_windows_poll(&state, "261221-quI1", now).await;
    let (repo_runs, worktree_runs) = (git_runs_in(&f.repo), git_runs_in(&wt));
    assert!(repo_runs >= 2 && worktree_runs >= 3, "the first poll is git's own: {repo_runs} reads of the checkout, {worktree_runs} of the worktree");
    let (second_work, second_detail) = the_windows_poll(&state, "261221-quI1", a_poll_later(now, 1)).await;
    assert_eq!((git_runs_in(&f.repo), git_runs_in(&wt)), (repo_runs, worktree_runs), "nothing moved, so the second poll runs no git");
    assert_eq!(first_work["repos"], second_work["repos"], "the bots view is the same answer");
    assert_eq!(first_work["uncommitted"], second_work["uncommitted"], "the bots view is the same answer");
    assert_eq!(first_detail["worktree"], second_detail["worktree"], "the task view is the same answer");
    assert_eq!(second_work["repos"], json!([{"repo": "app", "ahead": 0, "behind": 0}]), "{second_work}");
    assert_eq!(second_detail["worktree"][0]["files"], json!([]), "{second_detail}");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_landing_shows_at_the_next_poll_of_the_bots_and_the_tasks() {
    let f = round_fixture("api-quiet-landing");
    a_bot_session(&f.store, "demo", "nightwatch", "261221-b0t2");
    let _ = a_worktree_task(&f, "261221-quI2").await;
    let state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let now = std::time::Instant::now();
    let (level, _) = the_windows_poll(&state, "261221-quI2", now).await;
    assert_eq!(level["repos"], json!([{"repo": "app", "ahead": 0, "behind": 0}]), "{level}");
    let runs = git_runs_in(&f.repo);
    a_branch(&f, "bot/nightwatch", &[("bot.txt", "the bot's work\n")], "ticket 261221-abcD: the first");
    let (pushed, _) = the_windows_poll(&state, "261221-quI2", a_poll_later(now, 1)).await;
    assert_eq!(pushed["repos"], json!([{"repo": "app", "ahead": 1, "behind": 0}]), "a commit on the bot's branch is read at the next poll: {pushed}");
    assert!(git_runs_in(&f.repo) > runs, "the moved branch brought the checkout back to git");
    let g = |a: &[&str]| crate::project::git(&f.repo, a).unwrap();
    g(&["merge", "--ff-only", "bot/nightwatch"]);
    let runs = git_runs_in(&f.repo);
    let (landed, _) = the_windows_poll(&state, "261221-quI2", a_poll_later(now, 2)).await;
    assert_eq!(landed["repos"], json!([{"repo": "app", "ahead": 0, "behind": 0}]), "the landing is read at the next poll: {landed}");
    assert!(git_runs_in(&f.repo) > runs, "the landing moved the refs, so git read the checkout again");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn an_edit_of_an_open_round_shows_at_the_next_poll_and_so_does_the_rounds_last_edit() {
    let f = round_fixture("api-quiet-round");
    a_bot_session(&f.store, "demo", "nightwatch", "261221-b0t3");
    let wt = a_worktree_task(&f, "261221-quI3").await;
    let state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let now = std::time::Instant::now();
    let (quiet, _) = the_windows_poll(&state, "261221-quI3", now).await;
    assert_eq!(quiet["uncommitted"], 0, "{quiet}");
    let round = f.store.start_activity("261221-quI3", "agent", Some(1)).unwrap();
    std::fs::write(wt.join("draft.rs"), "fn main() {}\n").unwrap();
    let (running, running_detail) = the_windows_poll(&state, "261221-quI3", a_poll_later(now, 1)).await;
    assert_eq!(running["uncommitted"], 1, "while the round runs every poll is git's own: {running}");
    assert_eq!(running_detail["worktree"][0]["files"][0]["path"], "draft.rs", "{running_detail}");
    f.store.finish_activity(round, 1.0, "ok", None, Some(1)).unwrap();
    std::fs::write(wt.join("last.rs"), "the round's last edit, after the last poll\n").unwrap();
    let (done, _) = the_windows_poll(&state, "261221-quI3", a_poll_later(now, 2)).await;
    assert_eq!(done["uncommitted"], 2, "the first quiet poll after a round reads the worktree again: {done}");
    let runs = git_runs_in(&wt);
    let (still, _) = the_windows_poll(&state, "261221-quI3", a_poll_later(now, 3)).await;
    assert_eq!(still["uncommitted"], 2, "{still}");
    assert_eq!(git_runs_in(&wt), runs, "a quiet worktree keeps its answer");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn a_file_edited_in_a_quiet_checkout_shows_in_the_bots_view_once_its_answer_is_past_the_window() {
    let f = round_fixture("api-quiet-checkout");
    a_bot_session(&f.store, "demo", "nightwatch", "261221-b0t4");
    let _ = a_worktree_task(&f, "261221-quI4").await;
    let state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let (clean, _) = the_windows_poll(&state, "261221-quI4", std::time::Instant::now()).await;
    assert_eq!(clean["uncommitted"], 0, "{clean}");
    std::fs::write(f.repo.join("f"), "edited by hand\n").unwrap();
    let (kept, _) = the_windows_poll(&state, "261221-quI4", a_poll_later(std::time::Instant::now(), 1)).await;
    assert_eq!(kept["uncommitted"], 0, "inside the window the kept answer stands: {kept}");
    std::fs::write(f.repo.join("staged.txt"), "then staged\n").unwrap();
    crate::project::git(&f.repo, &["add", "staged.txt"]).unwrap();
    let (fresh, _) = the_windows_poll(&state, "261221-quI4", a_poll_later(std::time::Instant::now(), 2)).await;
    assert_eq!(fresh["uncommitted"], 2, "a staged file moved the index, so the checkout is read again at once: {fresh}");
    let _ = std::fs::remove_dir_all(&f.d);
}
