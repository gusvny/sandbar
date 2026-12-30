const RESOLVED: &str = "def add(a, b):\n    return a + b  # resolved: both sides\n";
const MARKED: &str = "<<<<<<< HEAD\ndef add(a, b):\n    return a + b  # main moved\n=======\ndef add(a, b):\n    return a - b  # the task\n>>>>>>> the task's commit\n";

fn commit_all(dir: &Path, message: &str) {
    git_ok(dir, &["add", "-A"]);
    git_ok(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", message]);
}

fn mid_rebase(f: &Fixture) -> String {
    let main = f.d.join("ws/app");
    std::fs::write(main.join("calc.py"), "def add(a, b):\n    return a + b  # main moved\n").unwrap();
    commit_all(&main, "main moved");
    let tip = git_ok(&main, &["rev-parse", "HEAD"]);
    std::fs::write(f.wt.join("calc.py"), "def add(a, b):\n    return a - b  # the task\n").unwrap();
    std::fs::write(f.wt.join("notes.txt"), "the task's notes\n").unwrap();
    commit_all(&f.wt, "the task's commit");
    let out = std::process::Command::new("git").args(["-C", &f.wt.to_string_lossy(), "rebase", &tip]).output().unwrap();
    assert!(!out.status.success(), "the rebase stops on the conflict");
    assert_eq!(git_ok(&f.wt, &["diff", "--name-only", "--diff-filter=U"]), "calc.py");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), tip, "stopped at the only commit: HEAD is the tip");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "UU calc.py\nA  notes.txt", "git staged what merged by itself; the conflicted path is left unmerged");
    assert!(std::fs::read_to_string(f.wt.join("calc.py")).unwrap().contains("<<<<<<< HEAD\n"), "the file carries markers until the round resolves it");
    tip
}

fn resolution_input(f: &Fixture, tip: &str) -> AgentIn {
    let mut input = f.input.clone();
    input.round = 2;
    input.rework = true;
    input.resume = true;
    input.rebase_resolution = true;
    input.agent_timeout = None;
    input.agent_stall_s = 30;
    input.repo.base_commit = tip.to_owned();
    input.repos = vec![input.repo.clone()];
    input.spec = "The merge ticket 261214-rEsL for bot/Otter brings the branch up to date onto the project's branch, and its rebase stopped on a conflict in this worktree.\nmain moved to the tip; the rebase is stopped at the commit that conflicted, these paths left unmerged: calc.py.\nResolve the conflicts in: calc.py.\nYour last step is to stage each resolved path: `git add <path>` for every one of calc.py.\n".into();
    input
}

fn rebase_under_way(wt: &Path) -> bool {
    PathBuf::from(git_ok(wt, &["rev-parse", "--git-path", "rebase-merge"])).is_dir()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resolution_round_that_leaves_the_resolved_path_unstaged_ends_done_and_the_control_plane_stages_it() {
    let f = fixture("task-agent-resolution-unstaged", "261214-rEsL");
    let tip = mid_rebase(&f);
    let input = resolution_input(&f, &tip);
    let (url, st) = scripted_gateway_editing(vec![report_body("done", "resolved calc.py, both sides kept")], f.wt.clone(), &[("calc.py", RESOLVED)], false).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx.clone() };
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "done", "a rebase under way is not a reason to fail the round: {:?}", out.report);
    assert!(out.commit.is_none(), "nothing is committed: the rebase's own commit carries the resolution");
    assert_eq!(out.report["summary"], "resolved calc.py, both sides kept", "the round keeps its own words");
    assert_eq!(out.report["files_changed"], json!(["calc.py"]), "the round's files are the resolved paths and its own edits, not what git staged for the commit it was applying: {:?}", out.report);
    assert_eq!(out.report["staged"], json!(["calc.py"]), "the report names what the control plane staged: {:?}", out.report);
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), tip, "HEAD is where the round found it");
    assert!(rebase_under_way(&f.wt), "the rebase is still under way, for the control plane or resolve_rebase to continue");
    assert_eq!(git_ok(&f.wt, &["diff", "--name-only", "--diff-filter=U"]), "", "no unmerged path is left");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "M  calc.py\nA  notes.txt", "the resolution is staged beside what git had staged; nothing is left unstaged");
    assert_eq!(std::fs::read_to_string(f.wt.join("calc.py")).unwrap(), RESOLVED);
    assert_eq!(git_ok(&f.wt, &["log", "-1", "--format=%s"]), "main moved", "no commit was made on the stopped step");

    let brief = brief_the_model_read(&st);
    assert!(brief.contains("- Never run \"git commit\", \"git rebase --continue\", \"git push\" or any other git command that changes history or remotes. `git add` is yours for one step only, the last one: staging each resolved path, as the brief below says. The control plane commits for you.\n- Verify your change"), "the rules give the round the one git write its brief names:\n{brief}");
    assert!(!brief.contains("\"git commit\", \"git add\", \"git push\""), "the plain round's rule is not said beside it:\n{brief}");
    assert!(brief.contains("Your last step is to stage each resolved path: `git add <path>` for every one of calc.py."), "the brief names the staging step:\n{brief}");

    let r = sandbar_ctl::activities::rebase::finish_stopped(&f.wt, None).unwrap();
    assert_eq!(r.outcome, "rebased", "resolve_rebase finishes the rebase from what was staged: {r:?}");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD~1"]), tip, "the task's commit sits on the tip");
    assert_eq!(git_ok(&f.wt, &["show", "HEAD:calc.py"]), RESOLVED.trim_end(), "the staged resolution is what was committed");
    assert_eq!(git_ok(&f.wt, &["show", "HEAD:notes.txt"]), "the task's notes", "the rest of the commit came with it");
    assert_eq!(git_ok(&f.wt, &["log", "-1", "--format=%an <%ae>%n%s"]), "t <t@x>\nthe task's commit", "the author and the subject are the commit's own");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "", "nothing is left staged or modified");
    assert!(!rebase_under_way(&f.wt), "the rebase is over");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resolution_round_that_staged_its_own_resolution_is_done_and_the_control_plane_stages_nothing() {
    let f = fixture("task-agent-resolution-staged", "261214-rEs2");
    let tip = mid_rebase(&f);
    let input = resolution_input(&f, &tip);
    let (url, _st) = scripted_gateway_editing(vec![report_body("done", "resolved and staged calc.py")], f.wt.clone(), &[("calc.py", RESOLVED)], true).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx.clone() };
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert!(out.commit.is_none(), "nothing is committed");
    assert_eq!(out.report["files_changed"], json!(["calc.py"]), "a path the round resolved and staged itself is still the round's change: {:?}", out.report);
    assert_eq!(out.report["staged"], json!([]), "the control plane staged nothing: {:?}", out.report);
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "M  calc.py\nA  notes.txt");
    assert_eq!(git_ok(&f.wt, &["diff", "--name-only", "--diff-filter=U"]), "");
    assert!(rebase_under_way(&f.wt));
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resolution_round_s_other_unstaged_change_is_staged_too_so_the_rebase_can_be_continued() {
    let f = fixture("task-agent-resolution-side-edit", "261214-rEs3");
    let tip = mid_rebase(&f);
    let input = resolution_input(&f, &tip);
    let (url, _st) = scripted_gateway_editing(
        vec![report_body("done", "resolved and staged calc.py; touched notes.txt")],
        f.wt.clone(),
        &[("calc.py", RESOLVED), ("notes.txt", "the task's notes, merged\n")],
        true,
    )
    .await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx.clone() };
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "done", "{:?}", out.report);
    assert_eq!(out.report["files_changed"], json!(["calc.py", "notes.txt"]), "sorted, as git lists them: {:?}", out.report);
    assert_eq!(out.report["staged"], json!(["notes.txt"]), "only what the round left unstaged: {:?}", out.report);
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "M  calc.py\nA  notes.txt", "nothing is left unstaged: git's continue refuses a change that is not staged");
    assert_eq!(sandbar_ctl::activities::rebase::Left::of(&f.wt).unwrap(), sandbar_ctl::activities::rebase::Left::default(), "what resolve_rebase asks before it continues holds");
    let r = sandbar_ctl::activities::rebase::finish_stopped(&f.wt, None).unwrap();
    assert_eq!(r.outcome, "rebased", "{r:?}");
    assert_eq!(git_ok(&f.wt, &["show", "HEAD:notes.txt"]), "the task's notes, merged");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "");
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resolution_round_that_reports_done_on_conflict_markers_fails_naming_them_and_stages_nothing() {
    let f = fixture("task-agent-resolution-markers-left", "261214-rEs4");
    let tip = mid_rebase(&f);
    let input = resolution_input(&f, &tip);
    let (url, _st) = scripted_gateway_editing(vec![report_body("done", "I resolved calc.py")], f.wt.clone(), &[("calc.py", MARKED)], false).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx.clone() };
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "failed", "{:?}", out.report);
    assert!(out.commit.is_none());
    assert_eq!(out.report["no_change"], json!("not_ready"));
    assert_eq!(out.report["files_changed"], json!([]));
    assert!(out.report.get("staged").is_none(), "nothing was staged: {:?}", out.report);
    let summary = out.report["summary"].as_str().unwrap();
    assert!(summary.contains("The round's tree is not ready: conflict markers in calc.py:1. Agent summary: I resolved calc.py"), "the reason names the file and the line: {summary}");
    assert!(!summary.contains("rebase is under way"), "a rebase under way is never the reason: {summary}");
    assert_eq!(git_ok(&f.wt, &["diff", "--name-only", "--diff-filter=U"]), "calc.py", "nothing was staged for a file that still carries markers");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "UU calc.py\nA  notes.txt", "the worktree is left as the round left it");
    assert!(rebase_under_way(&f.wt), "the rebase is left as it was, for the next round or a person");
    assert_eq!(git_ok(&f.wt, &["rev-parse", "HEAD"]), tip);
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resolution_round_that_touched_nothing_fails_naming_the_markers_and_the_hand_over_says_what_the_round_staged() {
    let f = fixture("task-agent-resolution-nothing", "261214-rEs5");
    let tip = mid_rebase(&f);
    let input = resolution_input(&f, &tip);
    let (url, _st) = scripted_gateway(vec![report_body("done", "nothing to do")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx.clone() };
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "failed", "{:?}", out.report);
    let summary = out.report["summary"].as_str().unwrap();
    assert!(summary.contains("The round's tree is not ready: conflict markers in calc.py:2."), "a round that touched nothing is told what the stopped rebase still holds, markers below the line both sides share: {summary}");
    assert_eq!(git_ok(&f.wt, &["diff", "--name-only", "--diff-filter=U"]), "calc.py");
    assert_eq!(git_ok(&f.wt, &["status", "--porcelain"]), "UU calc.py\nA  notes.txt", "nothing was staged");

    agent_row(&f, 2, "done", None, json!({"summary": "resolved", "files_changed": ["calc.py"], "staged": ["calc.py"], "verified": [], "not_verified": [], "open_questions": []}), None);
    let (url, st) = scripted_gateway(vec![report_body("blocked", "nothing to do")]).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx.clone() };
    let mut next = input.clone();
    next.round = 3;
    let out = run_round_n(&ctx, &next, 3).await;
    assert_eq!(out.status, "blocked", "{:?}", out.report);
    let brief = brief_the_model_read(&st);
    assert!(
        brief.contains("Files changed by agent round 2:\n- app:\n  no commit on its row: the round resolved a rebase that was under way, and such a round commits nothing: the rebase's own commit carries the resolution (the control plane staged what the round left unstaged: calc.py)\n  uncommitted in the worktree now:"),
        "the next round is told why there is no commit, and what was staged:\n{brief}"
    );
    let _ = std::fs::remove_dir_all(f.d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_round_keeps_the_rule_against_git_add_and_fails_on_a_rebase_under_way() {
    let f = fixture("task-agent-resolution-ordinary", "261214-rEs6");
    let tip = mid_rebase(&f);
    let mut input = resolution_input(&f, &tip);
    input.rebase_resolution = false;
    let (url, st) = scripted_gateway_editing(vec![report_body("done", "resolved calc.py")], f.wt.clone(), &[("calc.py", RESOLVED)], false).await;
    let ctx = Ctx { gateway: Gateway::with_proxy(&url, &url), ..f.ctx.clone() };
    let out = run_round_n(&ctx, &input, 2).await;
    assert_eq!(out.status, "failed", "a round that is not the ticket's resolution round is held to the old rule: {:?}", out.report);
    assert!(out.report["summary"].as_str().unwrap().contains("a rebase is under way in"), "{:?}", out.report);
    assert_eq!(git_ok(&f.wt, &["diff", "--name-only", "--diff-filter=U"]), "calc.py", "nothing was staged");
    let brief = brief_the_model_read(&st);
    assert!(brief.contains("- Never run \"git commit\", \"git add\", \"git push\" or any other git command that changes history or remotes. The control plane commits for you.\n- Verify your change"), "the plain round's rule is unchanged:\n{brief}");
    assert!(!brief.contains("yours for one step only"), "{brief}");
    let _ = std::fs::remove_dir_all(f.d);
}
