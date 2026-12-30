use super::*;
use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};

use crate::pr_tracking::{apply_task_jira_change, extract_jira, poll_task_prs_recorded, pr_title, prs_json_for_task, publish_task_prs, retitle_pr};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn lock_env() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

struct PathGuard {
    old: Option<OsString>,
}

impl PathGuard {
    fn prepend(dir: &Path) -> Self {
        let old = std::env::var_os("PATH");
        let mut paths = vec![dir.to_path_buf()];
        if let Some(o) = &old {
            paths.extend(std::env::split_paths(o));
        }
        let joined = std::env::join_paths(paths).unwrap();
        unsafe { std::env::set_var("PATH", joined) };
        Self { old }
    }
}

impl Drop for PathGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.old {
                Some(o) => std::env::set_var("PATH", o),
                None => std::env::remove_var("PATH"),
            }
        }
    }
}

pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    crate::project::git(dir, args).unwrap_or_else(|e| panic!("git {args:?} in {} failed: {e:#}", dir.display()))
}

pub(super) fn git_ok(dir: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git").args(["-C", &dir.to_string_lossy()]).args(args).env("GIT_TERMINAL_PROMPT", "0").output().map(|o| o.status.success()).unwrap_or(false)
}

pub(super) struct PrFixture {
    pub(super) d: PathBuf,
    pub(super) home: PathBuf,
    pub(super) ws: PathBuf,
    pub(super) bare_app: PathBuf,
    pub(super) bare_kb: PathBuf,
    pub(super) store: Store,
    pub(super) fake_state: PathBuf,
    _path_guard: PathGuard,
    _env_guard: MutexGuard<'static, ()>,
}

pub(super) fn make_remote_repo(root: &Path, ws: &Path, name: &str) -> PathBuf {
    let bare = root.join(format!("{name}-origin.git"));
    let seed = root.join(format!("{name}-seed"));
    git(root, &["init", "--bare", "-q", "-b", "main", &bare.to_string_lossy()]);
    git(root, &["clone", "-q", &bare.to_string_lossy(), &seed.to_string_lossy()]);
    std::fs::write(seed.join("README.md"), format!("init {name}\n")).unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "initial"]);
    git(&seed, &["push", "-q", "origin", "main"]);
    git(root, &["clone", "-q", &bare.to_string_lossy(), &ws.join(name).to_string_lossy()]);
    git(&ws.join(name), &["config", "user.email", "t@x"]);
    git(&ws.join(name), &["config", "user.name", "t"]);
    bare
}

fn write_fake_gh(bin: &Path, state: &Path) -> PathBuf {
    std::fs::create_dir_all(bin).unwrap();
    std::fs::create_dir_all(state.join("prs")).unwrap();
    let p = bin.join("gh");
    let script = r#"#!/usr/bin/env bash
set -u
STATE='__STATE__'
mkdir -p "$STATE/prs"
printf '%s\n' "$*" >> "$STATE/calls.log"
sub="${1:-}"
if [ "$sub" = "api" ]; then
  shift
  method="GET"
  apipath=""
  bodyarg=""
  while [ $# -gt 0 ]; do
    case "$1" in
      -X|--method) method="$2"; shift 2 ;;
      --raw-field|-f) bodyarg="$2"; shift 2 ;;
      repos/*) if [ -z "$apipath" ]; then apipath="$1"; fi; shift ;;
      *) shift ;;
    esac
  done
  if [ -f "$STATE/fail_api" ]; then
    printf 'HTTP 429 Too Many Requests\nRetry-After: 0\n' >&2
    exit 1
  fi
  if [ -f "$STATE/fail_api_once" ]; then
    c=$(cat "$STATE/fail_api_once")
    if [ "$c" -gt 0 ]; then
      printf '%s' "$((c - 1))" > "$STATE/fail_api_once"
      printf 'HTTP 502 Bad Gateway\nRetry-After: 0\n' >&2
      exit 1
    fi
  fi
  rest="${apipath#repos/}"
  owner="${rest%%/*}"
  rest2="${rest#*/}"
  repo="${rest2%%/*}"
  rest3="${rest2#*/}"
  kind="${rest3%%/*}"
  rest4="${rest3#*/}"
  num="${rest4%%/*}"
  tail5="${rest4#*/}"
  if [ "$method" = "POST" ] && [ "$kind" = "issues" ] && [ "$tail5" = "comments" ]; then
    seq=0
    [ -f "$STATE/comment_seq" ] && seq=$(cat "$STATE/comment_seq")
    seq=$((seq + 1))
    printf '%s' "$seq" > "$STATE/comment_seq"
    cid=$((7000 + seq))
    mkdir -p "$STATE/comments"
    printf '%s' "${bodyarg#body=}" > "$STATE/comments/$cid.txt"
    printf '%s\n' "$cid" >> "$STATE/posted_comment_ids.log"
    printf '{"id":%s,"databaseId":%s}\n' "$cid" "$cid"
    exit 0
  fi
  if [ "$tail5" = "reviews" ] && [ -f "$STATE/pr_${num}_reviews.json" ]; then
    cat "$STATE/pr_${num}_reviews.json"; exit 0
  fi
  if [ "$kind" = "issues" ] && [ "$tail5" = "comments" ] && [ -f "$STATE/pr_${num}_issue_comments.json" ]; then
    cat "$STATE/pr_${num}_issue_comments.json"; exit 0
  fi
  if [ "$kind" = "pulls" ] && [ "$tail5" = "comments" ] && [ -f "$STATE/pr_${num}_review_comments.json" ]; then
    cat "$STATE/pr_${num}_review_comments.json"; exit 0
  fi
  if [ "$kind" = "issues" ] && [ "$tail5" = "comments" ]; then
    echo '[]'; exit 0
  fi
  echo '[]'
  exit 0
fi
if [ "$sub" = "run" ]; then
  shift
  if [ "${1:-}" = "view" ]; then
    rid="${2:-}"
    if [ -f "$STATE/log_${rid}.txt" ]; then
      cat "$STATE/log_${rid}.txt"
    else
      printf 'log tail for run %s\n' "$rid"
    fi
    exit 0
  fi
fi
if [ "$sub" != "pr" ]; then
  exit 0
fi
shift
cmd="${1:-}"
shift || true
case "$cmd" in
  list)
    head=""; rslug=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --head) head="$2"; shift 2 ;;
        --repo) rslug="$2"; shift 2 ;;
        *) shift ;;
      esac
    done
    rkey=$(printf '%s' "$rslug" | tr '/' '_')
    key="${rkey}_$(printf '%s' "$head" | tr '/' '_')"
    if [ -f "$STATE/prs/open_$key.json" ]; then
      cat "$STATE/prs/open_$key.json"
    else
      echo '[]'
    fi
    ;;
  create)
    title=""; body=""; base=""; head=""; rslug=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --title) title="$2"; shift 2 ;;
        --body) body="$2"; shift 2 ;;
        --base) base="$2"; shift 2 ;;
        --head) head="$2"; shift 2 ;;
        --repo) rslug="$2"; shift 2 ;;
        *) shift 2 ;;
      esac
    done
    c=0
    [ -f "$STATE/create_count" ] && c=$(cat "$STATE/create_count")
    c=$((c + 1))
    printf '%s' "$c" > "$STATE/create_count"
    num=$((100 + c))
    url="https://github.com/acme/demo/pull/$num"
    printf '%s' "$title" > "$STATE/prs/pr_${num}_title"
    printf '%s' "$body" > "$STATE/prs/pr_${num}_body"
    printf 'OPEN' > "$STATE/prs/pr_${num}_state"
    rkey=$(printf '%s' "$rslug" | tr '/' '_')
    printf '[{"number":%s,"url":"%s"}]' "$num" "$url" > "$STATE/prs/open_${rkey}_$(printf '%s' "$head" | tr '/' '_').json"
    printf 'num=%s title=%s\n' "$num" "$title" >> "$STATE/creates.log"
    echo "$url"
    ;;
  edit)
    num="$1"; shift
    while [ $# -gt 0 ]; do
      case "$1" in
        --body)
          printf '%s' "$2" > "$STATE/prs/pr_${num}_body"
          printf '%s\n' "$num" >> "$STATE/edit_body.log"
          shift 2 ;;
        --title)
          printf '%s' "$2" > "$STATE/prs/pr_${num}_title"
          printf 'num=%s title=%s\n' "$num" "$2" >> "$STATE/edit_title.log"
          shift 2 ;;
        *) shift ;;
      esac
    done
    echo "https://github.com/acme/demo/pull/$num"
    ;;
  view)
    num="$1"; shift
    printf '%s\n' "$num" >> "$STATE/view.log"
    if [ -f "$STATE/view_${num}.json" ]; then
      cat "$STATE/view_${num}.json"
      exit 0
    fi
    st="OPEN"
    [ -f "$STATE/prs/pr_${num}_state" ] && st=$(cat "$STATE/prs/pr_${num}_state")
    title=""
    [ -f "$STATE/prs/pr_${num}_title" ] && title=$(cat "$STATE/prs/pr_${num}_title")
    esc=${title//\"/\\\"}
    printf '{"number":%s,"state":"%s","title":"%s","headRefOid":"sha%s","mergeCommit":{"oid":"merge%s"},"ci_state":"SUCCESS","review_state":"APPROVED","merge_state":"CLEAN"}\n' "$num" "$st" "$esc"
    ;;
esac
exit 0
"#.replace("__STATE__", &state.display().to_string());
    std::fs::write(&p, &script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

pub(super) async fn pr_fixture(tag: &str, two_repos: bool, repo_bare_list: &mut Vec<PathBuf>) -> PrFixture {
    let d = crate::test_dir(tag);
    let home = d.join("home");
    let ws = d.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let bare_app = make_remote_repo(&d, &ws, "app");
    let bare_kb = if two_repos { make_remote_repo(&d, &ws, "kb") } else { bare_app.clone() };
    repo_bare_list.push(bare_app.clone());
    let repos_toml = if two_repos {
        "[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[[repositories]]\nid = \"kb\"\nbranch = \"main\"\nmode = \"fast-forward\"\n"
    } else {
        "[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n"
    };
    let proj_toml = format!(
        "version = 1\nname = \"demo\"\n{repos_toml}[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[workflows.merge]\ndefinition = \"builtin.merge\"\n[roles.developer]\nmodel = \"test-model\"\n"
    );
    std::fs::write(ws.join("app").join("sandbar.project"), proj_toml).unwrap();
    std::os::unix::fs::symlink("app/sandbar.project", ws.join("sandbar.project")).unwrap();
    let store = Store::open(&home).unwrap();
    store.upsert_project("demo", &ws.to_string_lossy()).unwrap();
    a_bot_session(&store, "demo", "pbot", "sess-pbot");
    a_bot_session(&store, "demo", "offbot", "sess-offbot");
    std::fs::create_dir_all(home.join("secrets")).unwrap();
    std::fs::write(home.join("secrets").join("github-token"), "fakepat-value-123\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(home.join("secrets").join("github-token"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let env_guard = lock_env();
    let fake_bin = d.join("fake-bin");
    let fake_state = d.join("fake-gh-state");
    write_fake_gh(&fake_bin, &fake_state);
    let path_guard = PathGuard::prepend(&fake_bin);
    PrFixture { d, home, ws, bare_app, bare_kb, store, fake_state, _path_guard: path_guard, _env_guard: env_guard }
}

pub(super) fn new_task(owner: &str, title: &str, repos: Vec<&str>, jira: Option<&str>) -> crate::api::NewTask {
    crate::api::NewTask {
        project: "demo".into(),
        title: title.into(),
        desc: "implement the change and open a PR".into(),
        spec_files: Vec::new(),
        tags: Vec::new(),
        model_overrides: Value::Null,
        workflow: Some("quickdev".into()),
        repos: repos.into_iter().map(str::to_owned).collect(),
        created_by: format!("session:sess-{owner}"),
        owner: Some(owner.to_owned()),
        jira: jira.map(str::to_owned),
    }
}

pub(super) fn create_local_commit(worktree: &Path, name: &str) {
    std::fs::write(worktree.join(name), format!("change {name}\n")).unwrap();
    git(worktree, &["add", "."]);
    git(worktree, &["commit", "-qm", name]);
}

fn state_num_file(f: &PrFixture, name: &str) -> i64 {
    std::fs::read_to_string(f.fake_state.join(name)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

pub(super) fn count_lines(path: &Path) -> usize {
    std::fs::read_to_string(path).map(|s| s.lines().filter(|l| !l.is_empty()).count()).unwrap_or(0)
}

#[test]
fn jira_and_title_helpers_extract_strip_and_retitle() {
    assert_eq!(extract_jira("ENG-12 Fix thing", "body ABC-9"), Some("ENG-12".into()));
    assert_eq!(extract_jira("Fix thing", "relates to OPS-77 later"), Some("OPS-77".into()));
    assert_eq!(extract_jira("No ticket", "none here"), None);
    assert!(crate::pr_tracking::validate_jira("PROJ-123").unwrap().is_some());
    assert!(crate::pr_tracking::validate_jira("").unwrap().is_none());
    assert!(crate::pr_tracking::validate_jira("bad PROJ-1 extra").is_err());
    assert!(crate::pr_tracking::validate_jira("abc-1").is_err());
    assert_eq!(pr_title(Some("NEW-3"), "OLD-2  Keep  rest of title"), "NEW-3 Keep  rest of title");
    assert_eq!(pr_title(None, "OLD-2 Keep the rest"), "Keep the rest");
    assert_eq!(retitle_pr("HOT-5 Human edited title", Some("ENG-99")), "ENG-99 Human edited title");
}

#[tokio::test]
async fn bot_delivery_mode_api_roundtrip_and_validation() {
    let mut bares = Vec::new();
    let f = pr_fixture("bot-delivery-api", false, &mut bares).await;
    let state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    let get_list = http.get(format!("{base}/v1/bots?project=demo")).send().await.unwrap();
    assert_eq!(get_list.status(), reqwest::StatusCode::OK);
    let bots: Value = get_list.json().await.unwrap();
    let list = bots.as_array().cloned().or_else(|| bots["bots"].as_array().cloned()).unwrap_or_default();
    let pbot_row = list.iter().find(|b| b["name"] == "pbot").unwrap();
    assert_eq!(pbot_row["delivery_mode"], "off", "default delivery mode is off");

    let detail = http.get(format!("{base}/v1/bots/pbot?project=demo")).send().await.unwrap();
    assert_eq!(detail.json::<Value>().await.unwrap()["delivery_mode"], "off");

    for mode in ["task-pr", "merge-pr", "off"] {
        let r = http.patch(format!("{base}/v1/bots/pbot?project=demo")).json(&json!({"delivery_mode": mode})).send().await.unwrap();
        assert_eq!(r.status(), reqwest::StatusCode::OK, "set {mode}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["delivery_mode"], mode);
        assert_eq!(f.store.bot_delivery_mode_in(Some("demo"), "pbot").unwrap(), mode);
    }
    let via_post = http.post(format!("{base}/v1/bots/pbot/delivery?project=demo")).json(&json!({"delivery_mode": "task-pr"})).send().await.unwrap();
    assert_eq!(via_post.status(), reqwest::StatusCode::OK);
    assert_eq!(via_post.json::<Value>().await.unwrap()["delivery_mode"], "task-pr");

    let bad = http.patch(format!("{base}/v1/bots/pbot?project=demo")).json(&json!({"delivery_mode": "everything"})).send().await.unwrap();
    assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(f.store.bot_delivery_mode_in(Some("demo"), "pbot").unwrap(), "task-pr");
    let missing = http.patch(format!("{base}/v1/bots/missing?project=demo")).json(&json!({"delivery_mode": "task-pr"})).send().await.unwrap();
    assert_eq!(missing.status(), reqwest::StatusCode::NOT_FOUND);
    let _ = std::fs::remove_dir_all(&f.d);
}


#[tokio::test]
async fn task_pr_branches_come_from_fetched_origin_and_stay_isolated() {
    let mut bares = Vec::new();
    let f = pr_fixture("task-pr-branch", true, &mut bares).await;

    let off = crate::api::prepare_task(&f.store, new_task("offbot", "ordinary task", vec!["app"], None)).unwrap();
    assert_eq!(off.input.repos.iter().find(|r| r.id == "app").unwrap().branch, "bot/offbot");
    assert_eq!(count_lines(&f.fake_state.join("calls.log")), 0, "off task makes zero gh calls");

    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    let main_dir = f.ws.join("app");
    let origin_main_sha = git(&main_dir, &["rev-parse", "origin/main"]);
    std::fs::write(main_dir.join("local-only.txt"), "local main only\n").unwrap();
    git(&main_dir, &["add", "local-only.txt"]);
    git(&main_dir, &["commit", "-qm", "local main commit not on origin"]);
    let local_main_tip = git(&main_dir, &["rev-parse", "main"]);
    assert_ne!(local_main_tip, origin_main_sha);

    let t1 = crate::api::prepare_task(&f.store, new_task("pbot", "ENG-7 first PR task", vec!["app"], None)).unwrap();
    let t1_id = t1.row.id.clone();
    let t1_branch = format!("task/{t1_id}");
    let r1 = t1.input.repos.iter().find(|r| r.id == "app").unwrap();
    assert_eq!(r1.branch, t1_branch);
    assert_eq!(r1.base_commit, origin_main_sha, "base tip is fetched origin/main, not local main");
    assert_eq!(git(&main_dir, &["rev-parse", &format!("refs/heads/{t1_branch}")]), origin_main_sha);
    assert_eq!(git(&main_dir, &["rev-parse", "main"]), local_main_tip, "local main untouched");
    assert_eq!(f.store.task_jira(&t1_id).unwrap().as_deref(), Some("ENG-7"));

    let wt1 = PathBuf::from(&r1.worktree);
    create_local_commit(&wt1, "one.txt");
    let t1_head = git(&main_dir, &["rev-parse", &format!("refs/heads/{t1_branch}")]);

    let t2 = crate::api::prepare_task(&f.store, new_task("pbot", "second task", vec!["app"], Some("OPS-3"))).unwrap();
    let t2_id = t2.row.id.clone();
    let t2_branch = format!("task/{t2_id}");
    assert_ne!(t1_branch, t2_branch);
    assert!(!git_ok(&main_dir, &["merge-base", "--is-ancestor", &t1_head, &t2_branch]), "task 2 branch does not contain task 1 commit");
    assert!(git_ok(&main_dir, &["merge-base", "--is-ancestor", &t1_head, &t1_branch]), "task 1 branch has its commit");
    assert_eq!(git(&main_dir, &["rev-parse", "main"]), local_main_tip);
    assert_eq!(f.store.task_jira(&t2_id).unwrap().as_deref(), Some("OPS-3"));

    assert!(crate::api::prepare_task(&f.store, new_task("pbot", "bad jira task", vec!["app"], Some("not-jira"))).is_err());

    let opened_kb = crate::repo_open::open_repo(&f.store, &t1_id, "kb").unwrap();
    assert_eq!(opened_kb["branch"], json!(t1_branch));
    assert_eq!(git(&f.ws.join("kb"), &["rev-parse", &format!("refs/heads/{t1_branch}")]), git(&f.ws.join("kb"), &["rev-parse", "origin/main"]));

    let loaded = project::load_workspace(&f.ws).unwrap();
    let refusal = crate::api::open_merge_ticket_plan(&f.store, &loaded, "pbot", "bot/pbot").unwrap_err();
    assert!(format!("{refusal:?}").contains("delivery_mode=task-pr"), "{refusal:?}");
    let api_state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let open_merge_err = crate::api::open_merge(&api_state, "demo", "pbot", None, "pbot", None).await;
    assert!(open_merge_err.is_err(), "bot_action open_merge_ticket path also refused");

    f.store.set_bot_delivery_mode("pbot", Some("demo"), "off").unwrap();
    assert!(crate::api::open_merge_ticket_plan(&f.store, &loaded, "pbot", "bot/pbot").is_ok(), "after switching bot back to off merge ticket is allowed again");
    assert!(crate::pr_tracking::github_auth_for_round(&f.store, &f.home, "demo", Some("pbot"), &main_dir).is_none(), "off bot gets no github_auth");
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    f.store.set_bot_delivery_mode("offbot", Some("demo"), "merge-pr").unwrap();
    assert!(crate::pr_tracking::github_auth_for_round(&f.store, &f.home, "demo", Some("pbot"), &main_dir).is_some());
    assert!(crate::pr_tracking::github_auth_for_round(&f.store, &f.home, "demo", Some("offbot"), &main_dir).is_some(), "merge-pr bot dev rounds also get github_auth");
    assert!(crate::pr_tracking::github_auth_for_round(&f.store, &f.home, "demo", None, &main_dir).is_none(), "person task never gets github_auth");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn task_pr_publish_links_restart_jira_prs_api_and_cli() {
    let mut bares = Vec::new();
    let f = pr_fixture("task-pr-publish", true, &mut bares).await;
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    let t = crate::api::prepare_task(&f.store, new_task("pbot", "ABC-12 Improve parser output", vec!["app", "kb"], None)).unwrap();
    let task_id = t.row.id.clone();
    let t_branch = format!("task/{task_id}");
    let wt_app = PathBuf::from(&t.input.repos.iter().find(|r| r.id == "app").unwrap().worktree);
    let wt_kb = PathBuf::from(&t.input.repos.iter().find(|r| r.id == "kb").unwrap().worktree);

    crate::store::Store::start_round_slot(&f.store, &task_id, 1).unwrap();
    create_local_commit(&wt_app, "app-change.txt");

    let pub1 = publish_task_prs(&f.store, &task_id).unwrap();
    assert_eq!(pub1.status, "ok", "{}", pub1.detail);
    assert_eq!(pub1.prs.len(), 1, "kb has no diff so only one PR opened");
    assert_eq!(state_num_file(&f, "create_count"), 1);
    assert_eq!(count_lines(&f.fake_state.join("edit_body.log")), 0);
    let pr1_num = pub1.prs[0].pr_number;
    let remote_tip = git(&f.d, &["--git-dir", &f.bare_app.to_string_lossy(), "rev-parse", &format!("refs/heads/{t_branch}")]);
    let local_tip = git(&f.ws.join("app"), &["rev-parse", &format!("refs/heads/{t_branch}")]);
    assert_eq!(remote_tip, local_tip);
    assert!(!git_ok(&f.d, &["--git-dir", &f.bare_kb.to_string_lossy(), "rev-parse", "--verify", &format!("refs/heads/{t_branch}")]));
    assert_eq!(f.store.activities_of(&task_id).unwrap().into_iter().filter(|a| a.kind == "slot" && a.status.is_none()).count(), 0, "slot rows released while PRs tracked");

    create_local_commit(&wt_kb, "kb-change.txt");
    let pub2 = publish_task_prs(&f.store, &task_id).unwrap();
    assert_eq!(pub2.prs.len(), 2);
    assert_eq!(state_num_file(&f, "create_count"), 2);
    assert_eq!(count_lines(&f.fake_state.join("edit_body.log")), 2);
    for r in &pub2.prs {
        let body = std::fs::read_to_string(f.fake_state.join("prs").join(format!("pr_{}_body", r.pr_number))).unwrap();
        assert!(body.contains("本次跨仓变更拆为 2 个 PR"));
        for other in &pub2.prs {
            assert!(body.contains(&other.url));
        }
    }

    let store2 = Store::open(&f.home).unwrap();
    let pub_again = publish_task_prs(&store2, &task_id).unwrap();
    assert_eq!(pub_again.prs.len(), 2);
    assert_eq!(state_num_file(&f, "create_count"), 2, "restart/retry never duplicates gh pr create");
    assert_eq!(count_lines(&f.fake_state.join("edit_body.log")), 2);

    let conn = rusqlite::Connection::open(f.home.join("sandbar.db")).unwrap();
    conn.execute("DELETE FROM pr_tracks WHERE owner_kind = 'task' AND owner_id = ?1", rusqlite::params![task_id]).unwrap();
    drop(conn);
    let store3 = Store::open(&f.home).unwrap();
    let after_missing_rows = publish_task_prs(&store3, &task_id).unwrap();
    assert_eq!(after_missing_rows.status, "ok", "{}", after_missing_rows.detail);
    assert_eq!(after_missing_rows.prs.len(), 2, "{after_missing_rows:?}");
    assert_eq!(state_num_file(&f, "create_count"), 2, "existing open PR on same head reused via gh pr list without gh pr create");

    assert_eq!(std::fs::read_to_string(f.fake_state.join("prs").join(format!("pr_{pr1_num}_title"))).unwrap(), "ABC-12 Improve parser output");

    let state = a_quiet_api_state(&f.d, f.store.clone()).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    let bot_dir_patch = http.patch(format!("{base}/v1/bots/pbot?project=demo")).json(&json!({"delivery_mode": "merge-pr"})).send().await.unwrap();
    assert_eq!(bot_dir_patch.status(), reqwest::StatusCode::OK);
    let cli_args_bot = crate::cli::args::Args::parse(&["pbot".to_owned(), "task-pr".to_owned(), "--project".to_owned(), "demo".to_owned()]).unwrap();
    crate::cli::bot::set_delivery(cli_args_bot, &crate::cli::client::Api::new(port).unwrap()).await.unwrap();
    assert_eq!(f.store.bot_delivery_mode_in(Some("demo"), "pbot").unwrap(), "task-pr");
    let bad_cli = crate::cli::args::Args::parse(&["pbot".to_owned(), "weird".to_owned()]).unwrap();
    assert!(crate::cli::bot::set_delivery(bad_cli, &crate::cli::client::Api::new(port).unwrap()).await.is_err());

    let bad_patch = http.patch(format!("{base}/v1/tasks/{task_id}")).json(&json!({"jira": "not valid"})).send().await.unwrap();
    assert_eq!(bad_patch.status(), reqwest::StatusCode::BAD_REQUEST);

    let cli_jira = crate::cli::args::Args::parse(&[task_id.clone(), "OPS-77".to_owned()]).unwrap();
    crate::cli::task::set_jira(cli_jira, &crate::cli::client::Api::new(port).unwrap()).await.unwrap();
    assert_eq!(f.store.task_jira(&task_id).unwrap().as_deref(), Some("OPS-77"));
    assert_eq!(std::fs::read_to_string(f.fake_state.join("prs").join(format!("pr_{pr1_num}_title"))).unwrap(), "OPS-77 Improve parser output");

    std::fs::write(f.fake_state.join("prs").join(format!("pr_{pr1_num}_title")), "HOT-3 Human rewrote title keep me").unwrap();
    let _ = publish_task_prs(&f.store, &task_id).unwrap();
    let poll_once = poll_task_prs_recorded(&f.store, &task_id).unwrap();
    assert!(!poll_once.all_merged);
    assert_eq!(std::fs::read_to_string(f.fake_state.join("prs").join(format!("pr_{pr1_num}_title"))).unwrap(), "HOT-3 Human rewrote title keep me");
    apply_task_jira_change(&f.store, &task_id, Some("ZZ-8".into())).unwrap();
    assert_eq!(std::fs::read_to_string(f.fake_state.join("prs").join(format!("pr_{pr1_num}_title"))).unwrap(), "ZZ-8 Human rewrote title keep me");

    let clear_cli = crate::cli::args::Args::parse(&[task_id.clone(), String::new()]).unwrap();
    crate::cli::task::set_jira(clear_cli, &crate::cli::client::Api::new(port).unwrap()).await.unwrap();
    assert_eq!(f.store.task_jira(&task_id).unwrap(), None);
    assert_eq!(std::fs::read_to_string(f.fake_state.join("prs").join(format!("pr_{pr1_num}_title"))).unwrap(), "Human rewrote title keep me");

    let got = http.get(format!("{base}/v1/tasks/{task_id}")).send().await.unwrap();
    let tv: Value = got.json().await.unwrap();
    for p in tv["prs"].as_array().unwrap() {
        for k in ["repo", "number", "url", "state", "ci_state", "review_state", "merge_state"] {
            assert!(p.get(k).is_some(), "prs entry missing {k}");
        }
    }
    assert_eq!(tv["prs"].as_array().unwrap().len(), 2);
    let listed = http.get(format!("{base}/v1/tasks")).send().await.unwrap();
    let lv: Value = listed.json().await.unwrap();
    let arr = lv.as_array().cloned().or_else(|| lv["tasks"].as_array().cloned()).unwrap_or_default();
    assert_eq!(arr.iter().find(|x| x["id"] == task_id).unwrap()["prs"].as_array().unwrap().len(), 2);
    let calls = std::fs::read_to_string(f.fake_state.join("calls.log")).unwrap_or_default();
    assert!(!calls.contains("fakepat-value-123"));
    let _ = prs_json_for_task(&f.store, &task_id);
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn task_pr_push_non_fast_forward_waits_without_force_push() {
    let mut bares = Vec::new();
    let f = pr_fixture("task-pr-nonff", false, &mut bares).await;
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    let t = crate::api::prepare_task(&f.store, new_task("pbot", "Diverged branch", vec!["app"], None)).unwrap();
    let task_id = t.row.id.clone();
    let branch = format!("task/{task_id}");
    let wt = PathBuf::from(&t.input.repos[0].worktree);
    create_local_commit(&wt, "local-a.txt");

    let remote_clone = f.d.join("remote-pusher");
    git(&f.d, &["clone", "-q", &f.bare_app.to_string_lossy(), &remote_clone.to_string_lossy()]);
    git(&remote_clone, &["config", "user.email", "t@x"]);
    git(&remote_clone, &["config", "user.name", "t"]);
    git(&remote_clone, &["checkout", "-q", "-b", "other", "origin/main"]);
    std::fs::write(remote_clone.join("remote-b.txt"), "remote b\n").unwrap();
    git(&remote_clone, &["add", "."]);
    git(&remote_clone, &["commit", "-qm", "divergent remote commit"]);
    git(&remote_clone, &["push", "-q", "origin", &format!("other:refs/heads/{branch}")]);

    let out = publish_task_prs(&f.store, &task_id).unwrap();
    assert_eq!(out.status, "push_rejected", "{}", out.detail);
    assert!(out.detail.contains("非快进") || out.detail.contains("push"));
    assert_eq!(state_num_file(&f, "create_count"), 0, "push rejected so no PR created");
    assert_eq!(f.store.pr_tracks_for("task", &task_id).unwrap().len(), 0);
    let _ = std::fs::remove_dir_all(&f.d);
}

#[tokio::test]
async fn pr_poll_converges_multipr_partial_and_full_with_recorded_rows() {
    let mut bares = Vec::new();
    let f = pr_fixture("task-pr-converge", true, &mut bares).await;
    f.store.set_bot_delivery_mode("pbot", Some("demo"), "task-pr").unwrap();
    let t = crate::api::prepare_task(&f.store, new_task("pbot", "Two PR convergence", vec!["app", "kb"], None)).unwrap();
    let task_id = t.row.id.clone();
    for repo in ["app", "kb"] {
        let wt = PathBuf::from(&t.input.repos.iter().find(|r| r.id == repo).unwrap().worktree);
        create_local_commit(&wt, &format!("{repo}-f.txt"));
    }
    let pub_out = publish_task_prs(&f.store, &task_id).unwrap();
    assert_eq!(pub_out.prs.len(), 2);
    let pr_app = pub_out.prs.iter().find(|r| r.repo == "app").unwrap().clone();
    let pr_kb = pub_out.prs.iter().find(|r| r.repo == "kb").unwrap().clone();

    std::fs::write(f.fake_state.join("prs").join(format!("pr_{}_state", pr_app.pr_number)), "MERGED").unwrap();
    let p1 = poll_task_prs_recorded(&f.store, &task_id).unwrap();
    assert!(!p1.all_merged && !p1.paused_closed);
    assert_eq!(p1.prs.iter().find(|r| r.repo == "app").unwrap().last_state, "MERGED");
    assert_eq!(p1.prs.iter().find(|r| r.repo == "kb").unwrap().last_state, "OPEN");
    let app_branch_sha = git(&f.ws.join("app"), &["rev-parse", &format!("refs/heads/{}", pr_app.branch)]);
    let views_after_merge = count_lines(&f.fake_state.join("view.log"));

    std::fs::write(f.fake_state.join("prs").join(format!("pr_{}_state", pr_kb.pr_number)), "CLOSED").unwrap();
    let p2 = poll_task_prs_recorded(&f.store, &task_id).unwrap();
    assert!(p2.paused_closed && !p2.all_merged);
    assert!(p2.detail.contains("已合并 1 个，被关未合并 1 个，仍开放 0 个"), "{}", p2.detail);
    assert!(p2.detail.contains(&pr_app.url) && p2.detail.contains(&pr_kb.url));
    assert_eq!(count_lines(&f.fake_state.join("view.log")), views_after_merge + 1, "already-merged PR never polled again");
    let rows_p2 = f.store.pr_tracks_for("task", &task_id).unwrap();
    assert!(rows_p2.iter().all(|r| !r.last_notified_key.is_empty()));
    let _ = poll_task_prs_recorded(&f.store, &task_id).unwrap();
    assert_eq!(count_lines(&f.fake_state.join("view.log")), views_after_merge + 2);
    assert_eq!(f.store.task(&task_id).unwrap().unwrap().close_state, None, "task stays open while tracking/paused");
    assert_eq!(git(&f.ws.join("app"), &["rev-parse", &format!("refs/heads/{}", pr_app.branch)]), app_branch_sha, "merged PR branch not touched");

    let t2 = crate::api::prepare_task(&f.store, new_task("pbot", "All merged convergence", vec!["app", "kb"], None)).unwrap();
    let tid2 = t2.row.id.clone();
    for repo in ["app", "kb"] {
        let wt = PathBuf::from(&t2.input.repos.iter().find(|r| r.id == repo).unwrap().worktree);
        create_local_commit(&wt, &format!("{repo}-second.txt"));
    }
    let pub2 = publish_task_prs(&f.store, &tid2).unwrap();
    for r in &pub2.prs {
        std::fs::write(f.fake_state.join("prs").join(format!("pr_{}_state", r.pr_number)), "MERGED").unwrap();
    }
    let final_poll = poll_task_prs_recorded(&f.store, &tid2).unwrap();
    assert!(final_poll.all_merged, "{}", final_poll.detail);
    let _ = poll_task_prs_recorded(&f.store, &tid2).unwrap();
    let land_rows = f.store.activities_of(&tid2).unwrap().into_iter().filter(|a| a.kind == "land" && a.status.as_deref() == Some("green")).count();
    assert_eq!(land_rows, 1, "exactly one land activity green row recorded");

    let pr_poll_rows: Vec<_> = f.store.activities_of(&task_id).unwrap().into_iter().filter(|a| a.kind == "pr_poll").collect();
    assert!(!pr_poll_rows.is_empty());
    assert!(pr_poll_rows.iter().all(|a| a.status.as_deref() == Some("green")), "every pr_poll activity row has status set, no NULL rows");

    let ctx = crate::activities::Ctx {
        store: f.store.clone(),
        events: EventLog::new(),
        gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"),
        gateway_proxy: String::new(),
        data_dir: f.home.clone(),
    };
    let close_out = crate::activities::perform_close(&ctx, crate::types::CloseIn {
        task: tid2.clone(),
        project: "demo".into(),
        workspace: f.ws.to_string_lossy().into_owned(),
        title: t2.row.title.clone(),
        desc: t2.row.desc.clone(),
        spec_files: Vec::new(),
        close_state: "completed".into(),
        reason: Some(final_poll.detail.clone()),
        landed: final_poll.landed_pairs.clone(),
        history: json!({"kind": "local", "dir": f.d.join("history").to_string_lossy(), "run_dir": f.ws.join(".sandbar/runs").join(&tid2).join("run").to_string_lossy()}),
        token_ids: Vec::new(),
        rounds: 1,
        no_checks: false,
        actor: None,
        review_note: None,
    }).await.unwrap();
    assert_eq!(close_out.close_state, "completed", "{:?}", close_out.reason);
    let closed_row = f.store.task(&tid2).unwrap().unwrap();
    assert_eq!(closed_row.close_state.as_deref(), Some("completed"));
    assert!(final_poll.detail.contains("merge commit") && final_poll.prs.iter().all(|r| final_poll.detail.contains(&r.url)));
    for r in &t2.input.repos {
        assert!(!Path::new(&r.worktree).exists(), "worktree cleaned after all PRs merged");
    }
    let _ = std::fs::remove_dir_all(&f.d);
}

#[test]
fn github_remote_and_token_parsing_is_safe() {
    let ssh = crate::github::parse_remote_url("git@github.com:acme/widget.git").unwrap();
    assert_eq!((ssh.host.as_str(), ssh.owner.as_str(), ssh.repo.as_str()), ("github.com", "acme", "widget"));
    let https = crate::github::parse_remote_url("https://github.example.com/org/sub/repo.git").unwrap();
    assert_eq!(https.host, "github.example.com");
    assert_eq!(https.repo, "repo");
    let missing_home = crate::test_dir("gh-missing-token");
    let err = crate::github::read_token(&missing_home).unwrap_err().to_string();
    assert!(err.contains("github-token") && err.contains("not found"), "{err}");
    std::fs::create_dir_all(missing_home.join("secrets")).unwrap();
    std::fs::write(missing_home.join("secrets").join("github-token"), "   \n").unwrap();
    assert!(crate::github::read_token(&missing_home).is_err());
    std::fs::write(missing_home.join("secrets").join("github-token"), "  my-pat-secret  \n").unwrap();
    assert_eq!(crate::github::read_token(&missing_home).unwrap(), "my-pat-secret");
    let _ = std::fs::remove_dir_all(&missing_home);
}
