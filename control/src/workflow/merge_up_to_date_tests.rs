use super::*;
use std::path::{Path, PathBuf};

const BOT: &str = "bot/nightwatch";

fn g(dir: &Path, args: &[&str]) -> String {
    crate::project::git(dir, args).unwrap()
}

fn commit(dir: &Path, message: &str) -> String {
    g(dir, &["add", "-A"]);
    g(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", message]);
    g(dir, &["rev-parse", "HEAD"])
}

struct Fixture {
    d: PathBuf,
    main: PathBuf,
    wt: PathBuf,
    base: String,
    bot: String,
    tip: String,
}

const BRANCH_WORK: [(&str, &str); 3] = [("notes/one.md", "one\n"), ("notes/two.md", "two\n"), ("notes/three.md", "three\n")];
const MAIN_WORK: [(&str, &str); 6] = [
    ("design/a.md", "a\n"),
    ("design/b.md", "b\n"),
    ("design/c.md", "c\n"),
    ("design/d.md", "d\n"),
    ("design/e.md", "e\n"),
    ("design/f.md", "f\n"),
];

fn fixture(tag: &str, branch: &[(&str, &str)], main: &[(&str, &str)]) -> Fixture {
    let d = crate::test_dir(tag);
    let repo = d.join("knowledge");
    std::fs::create_dir_all(&repo).unwrap();
    g(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README"), "base\n").unwrap();
    let base = commit(&repo, "base");
    g(&repo, &["checkout", "-q", "-b", BOT]);
    for (p, text) in branch {
        std::fs::create_dir_all(repo.join(p).parent().unwrap()).unwrap();
        std::fs::write(repo.join(p), text).unwrap();
        commit(&repo, &format!("ticket 261213-abcD: {p}"));
    }
    let bot = g(&repo, &["rev-parse", "HEAD"]);
    g(&repo, &["checkout", "-q", "main"]);
    for (p, text) in main {
        std::fs::create_dir_all(repo.join(p).parent().unwrap()).unwrap();
        std::fs::write(repo.join(p), text).unwrap();
        commit(&repo, &format!("history: task 261213-xyzW completed ({p})"));
    }
    let tip = g(&repo, &["rev-parse", "HEAD"]);
    let wt = d.join("runs/261213-mErG/knowledge");
    crate::worktrees::create(&repo, &wt, &bot).unwrap();
    Fixture { d: d.clone(), main: repo, wt, base, bot, tip }
}

fn ticket(f: &Fixture) -> (crate::store::Store, crate::activities::Ctx, crate::store::TaskRow) {
    let store = crate::store::Store::open(&f.d.join("home")).unwrap();
    let row = crate::store::TaskRow {
        id: "261213-mErG".into(),
        project: "demo".into(),
        created_by: "nightwatch".into(),
        owner: Some("nightwatch".into()),
        created_at: crate::store::now(),
        tags: json!(["merge"]),
        title: "merge bot/nightwatch".into(),
        desc: "d".into(),
        spec_files: json!([]),
        model_overrides: json!({}),
        workflow: crate::types::MERGE_WORKFLOW_NAME.into(),
        workflow_id: Some("task-261213-mErG".into()),
        worktrees: json!([{"repo": "knowledge", "branch": "main", "base_commit": f.base, "commit": null, "merge_source": BOT, "merge_source_commit": f.bot}]),
        rounds: 0,
        close_state: None,
        modified_at: crate::store::now(),
        interrupts: 0, bases: serde_json::json!({}),
    };
    store.insert_task(&row).unwrap();
    let ctx = crate::activities::Ctx {
        store: store.clone(),
        events: crate::events::EventLog::new(),
        gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"),
        gateway_proxy: String::new(),
        data_dir: f.d.clone(),
    };
    (store, ctx, row)
}

fn rebase_in(f: &Fixture, commit: &str, round: i64) -> RebaseIn {
    RebaseIn {
        task: "261213-mErG".into(),
        repo: RepoTarget { id: "knowledge".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: f.base.clone(), worktree: f.wt.to_string_lossy().into_owned() },
        commit: commit.to_owned(),
        base_branch: Some("main".into()),
        round,
    }
}

fn refusal_of(r: Result<(String, String), crate::activities::LandProblem>) -> String {
    match r {
        Ok(found) => panic!("the approval's check passed {found:?} where it had to refuse"),
        Err(crate::activities::LandProblem::Refused(reason)) => reason,
        Err(other) => panic!("not a refusal: {other:?}"),
    }
}

fn count(f: &Fixture, from: &str, to: &str) -> String {
    g(&f.main, &["rev-list", "--count", &format!("{from}..{to}")]).trim().to_owned()
}

fn out(repo: &str, outcome: &str, old: &str, new: Option<&str>, onto: &str) -> RebaseOut {
    RebaseOut {
        outcome: outcome.to_owned(),
        repo: repo.to_owned(),
        branch: BOT.to_owned(),
        old_commit: old.to_owned(),
        new_commit: new.map(str::to_owned),
        onto: onto.to_owned(),
        tree: new.map(|c| format!("tree-of-{c}")),
        conflicts: Vec::new(),
        reason: None,
        round_commit: None,
        worktree_commit: None,
        checks_stand: false,
        activity_id: 1,
    }
}

#[test]
fn a_branch_ahead_and_behind_with_no_file_in_common_is_rebased_by_the_ticket_stands_linear_on_the_target_and_the_approval_lands() {
    let f = fixture("merge-up-to-date-diverged", &BRANCH_WORK, &MAIN_WORK);
    let distance = g(&f.main, &["rev-list", "--left-right", "--count", &format!("main...{BOT}")]).split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(distance, vec!["6", "3"], "the source branch is three commits ahead of the target and six landings behind it");
    assert!(g(&f.main, &["diff", "--name-only", &f.base, BOT]).lines().all(|p| p.starts_with("notes/")), "no file in common with the target's six landings");
    let (_, ctx, row) = ticket(&f);
    let first = crate::activities::Acts::merge_sync_step(&ctx, rebase_in(&f, &f.bot, 1), BOT, &row).unwrap();
    assert_eq!((first.outcome.as_str(), first.old_commit.as_str(), first.onto.as_str(), first.conflicts.len()), ("rebased", f.bot.as_str(), f.tip.as_str(), 0), "{first:?}");
    let candidate = first.new_commit.clone().expect("the rebased tip");
    assert!(crate::activities::rebase::is_descendant(&f.main, &f.tip, &candidate).unwrap(), "the candidate is linear on the target");
    assert_eq!(g(&f.main, &["merge-base", "main", BOT]), f.tip, "it stands on the target's tip");
    assert_eq!(count(&f, "main", BOT), "3", "and holds the branch's three commits over it, each once");
    assert_eq!(count(&f, BOT, "main"), "0", "with nothing of the target outside it");
    assert_eq!(g(&f.main, &["log", "--format=%s", &format!("{}..{BOT}", f.tip)]).lines().collect::<Vec<_>>(), ["ticket 261213-abcD: notes/three.md", "ticket 261213-abcD: notes/two.md", "ticket 261213-abcD: notes/one.md"], "the branch's own commits, newest first");
    assert_eq!(g(&f.main, &["rev-parse", &format!("refs/heads/{BOT}")]), candidate, "the clean rebase moved the branch");
    assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), f.tip, "the target did not move: a person's approval does that");
    assert_eq!(g(&f.wt, &["status", "--porcelain"]), "", "nothing is left behind in the ticket's worktree");

    let mut changed = BTreeMap::from([("knowledge".to_owned(), f.bot.clone())]);
    let mut onto: BTreeMap<String, String> = BTreeMap::new();
    merge_candidate_note(&first, &mut changed, &mut onto);
    assert_eq!((changed["knowledge"].as_str(), onto["knowledge"].as_str()), (candidate.as_str(), f.tip.as_str()), "the rebased tip is the candidate the ticket pins");
    assert_eq!(merge_verify_commit(&merge_verify_repo(&rebase_in(&f, "", 1).repo, &onto), &changed), candidate, "and the commit its verifications are asked to test");

    let (target_tip, source_tip) = crate::activities::merge::check(&f.main, "main", BOT, &changed["knowledge"]).expect("the pinned candidate fast-forwards the target");
    assert_eq!((target_tip.as_str(), source_tip.as_str()), (f.tip.as_str(), candidate.as_str()));
    crate::activities::merge::fast_forward(&f.main, "main", &source_tip, &target_tip, "261213-mErG").unwrap();
    assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), candidate, "the approval lands: the project branch is the pinned candidate");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[test]
fn the_approval_lands_what_the_ticket_brought_up_to_date_when_the_project_branch_moved_and_never_a_later_tip() {
    let f = fixture("merge-up-to-date-approval", &BRANCH_WORK, &MAIN_WORK);
    let (store, ctx, row) = ticket(&f);
    let first = crate::activities::Acts::merge_sync_step(&ctx, rebase_in(&f, &f.bot, 1), BOT, &row).unwrap();
    let c1 = first.new_commit.clone().unwrap();
    let mut changed = BTreeMap::from([("knowledge".to_owned(), f.bot.clone())]);
    let mut onto: BTreeMap<String, String> = BTreeMap::new();
    merge_candidate_note(&first, &mut changed, &mut onto);
    let landing = MergeLanding { approved: changed.clone(), tries: 0 };

    g(&f.main, &["checkout", "-q", "main"]);
    for (p, text) in [("design/g.md", "g\n"), ("design/h.md", "h\n")] {
        std::fs::write(f.main.join(p), text).unwrap();
        commit(&f.main, &format!("history: task 261213-lateR completed ({p})"));
    }
    let moved = g(&f.main, &["rev-parse", "refs/heads/main"]);
    assert_eq!(landing.approved["knowledge"], c1, "the person approved the candidate the ticket pinned");
    let refusal = refusal_of(crate::activities::merge::check(&f.main, "main", BOT, &changed["knowledge"]));
    assert!(merge_project_branch_moved(&refusal) && refusal.contains("nothing moved"), "the approval found the target moved under the candidate: {refusal}");
    assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), moved, "and nothing moved");

    let kept = merge_landing_kept(Some(&landing), &refusal).expect("only the project branch moved: the approval stays in hand");
    assert_eq!((kept.tries, kept.approved["knowledge"].as_str()), (1, c1.as_str()));
    let t = store.task("261213-mErG").unwrap().unwrap();
    let second = crate::activities::Acts::merge_sync_step(&ctx, rebase_in(&f, &c1, 2), BOT, &t).unwrap();
    let c2 = second.new_commit.clone().unwrap();
    assert_eq!((second.outcome.as_str(), second.old_commit.as_str(), second.onto.as_str(), second.conflicts.len()), ("rebased", c1.as_str(), moved.as_str(), 0), "{second:?}");
    let brought = MergeBrought { outcomes: vec![second.clone()], first_pass: true };
    assert!(merge_brought_the_approved(&brought, &kept), "a clean first pass that started from the approved commit is the approved work, brought up to date");
    merge_candidate_note(&second, &mut changed, &mut onto);
    assert_eq!(changed["knowledge"], c2, "the ticket pins what it brought the candidate to");
    assert!(crate::activities::rebase::is_descendant(&f.main, &moved, &c2).unwrap() && count(&f, "main", BOT) == "3" && count(&f, BOT, "main") == "0", "linear on the moved target, the same three commits");
    for (p, text) in BRANCH_WORK.iter().chain(MAIN_WORK.iter()).chain([("design/g.md", "g\n"), ("design/h.md", "h\n")].iter()) {
        assert_eq!(std::fs::read_to_string(f.wt.join(p)).unwrap(), *text, "{p}: the target's landings and the branch's work are both there");
    }
    let (target_tip, source_tip) = crate::activities::merge::check(&f.main, "main", BOT, &changed["knowledge"]).expect("the candidate the ticket just pinned fast-forwards the moved target");
    assert_eq!((target_tip.as_str(), source_tip.as_str()), (moved.as_str(), c2.as_str()));
    crate::activities::merge::fast_forward(&f.main, "main", &source_tip, &target_tip, "261213-mErG").unwrap();
    assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), c2, "the one approval lands it: no person is asked a second time for a rebase the ticket could do");
    let refreshed = crate::activities::merge::update_main_checkout(&f.wt, "main", &moved, &c2);
    assert!(refreshed.note.contains("refreshed to"), "{}", refreshed.note);
    assert_eq!(std::fs::read_to_string(f.main.join("notes/one.md")).unwrap(), "one\n", "the checkout follows the landing");
    assert!(merge_landing_kept(Some(&MergeLanding { approved: kept.approved.clone(), tries: MERGE_LANDING_TRIES }), &refusal).is_none(), "but only twice under one approval: at the bound a person is asked again");

    g(&f.main, &["checkout", "-q", BOT]);
    std::fs::write(f.main.join("notes/four.md"), "four\n").unwrap();
    let later = commit(&f.main, "ticket 261213-lateT: landed on the branch after the approval");
    g(&f.main, &["checkout", "-q", "main"]);
    let moved_on = refusal_of(crate::activities::merge::check(&f.main, "main", BOT, &c2));
    assert!(moved_on.contains(&format!("{BOT} moved from {c2} to {later} after the verifications")), "{moved_on}");
    assert!(merge_landing_kept(Some(&kept), &moved_on).is_none(), "a source branch that moved on to a later tip is never landed under the approval");
    assert!(!merge_brought_the_approved(&MergeBrought { outcomes: vec![out("knowledge", "up-to-date", &later, None, &moved)], first_pass: true }, &kept), "nor is a pass that started from that later tip");
    assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), c2, "nothing moved");
    let _ = std::fs::remove_dir_all(&f.d);
}

#[test]
fn a_rebase_that_stops_on_a_conflict_refuses_by_name_and_nothing_moves() {
    let f = fixture("merge-up-to-date-conflict", &[("notes/one.md", "one\n"), ("f", "the branch\n")], &[("design/a.md", "a\n"), ("f", "main\n")]);
    let (store, ctx, row) = ticket(&f);
    let stopped = crate::activities::Acts::merge_sync_step(&ctx, rebase_in(&f, &f.bot, 1), BOT, &row).unwrap();
    assert_eq!((stopped.outcome.as_str(), stopped.conflicts.clone(), stopped.onto.as_str(), stopped.old_commit.as_str()), ("conflict", vec!["f".to_owned()], f.tip.as_str(), f.bot.as_str()), "{stopped:?}");
    let reason = stopped.reason.clone().unwrap_or_default();
    assert!(reason.contains(&format!("the rebase of {BOT} onto main (onto {}) stopped at a conflict in: f", f.tip)) && reason.contains(CAUSE_REBASE), "the refusal names the file: {reason}");
    assert_eq!(merge_sync_next(&[stopped.clone()]), MergeSync::Conflict { reasons: vec![reason.clone()], files: vec!["f".to_owned()], tips: vec![f.tip.clone()] }, "the ticket's next step is the conflict's, with the file named");
    assert!(merge_resolution_spec("261213-mErG", BOT, &[f.tip.clone()], &["f".to_owned()]).contains("these paths left unmerged: f"), "and so is the bot's round");
    assert_eq!(g(&f.main, &["rev-parse", &format!("refs/heads/{BOT}")]), f.bot, "the branch did not move");
    assert_eq!(g(&f.main, &["rev-parse", "refs/heads/main"]), f.tip, "nor did the target");
    let refusal = refusal_of(crate::activities::merge::check(&f.main, "main", BOT, &f.bot));
    assert!(refusal.contains("not a fast-forward") && refusal.contains("nothing moved"), "an approval over it is refused and nothing moves: {refusal}");
    assert!(!merge_brought_the_approved(&MergeBrought { outcomes: vec![stopped.clone()], first_pass: true }, &MergeLanding { approved: BTreeMap::from([("knowledge".to_owned(), f.bot.clone())]), tries: 0 }), "a conflict is not the approved work: no approval lands it");
    let t = store.task("261213-mErG").unwrap().unwrap();
    assert_eq!((t.worktrees[0]["rebase_from"].clone(), t.worktrees[0]["rebase_stopped_at"].is_boolean()), (json!(f.bot), false), "the ticket says where the rebase stands: {}", t.worktrees[0]);
    assert!(crate::activities::rebase::in_progress(&f.wt).unwrap(), "the rebase is left where it stopped, for the bot's resolution round");
    g(&f.wt, &["rebase", "--abort"]);
    let _ = std::fs::remove_dir_all(&f.d);
}

#[test]
fn an_approval_is_carried_only_over_a_moved_project_branch_twice_and_never_over_a_later_tip_or_anything_else() {
    let approved = BTreeMap::from([("knowledge".to_owned(), "c1".to_owned())]);
    let landing = MergeLanding { approved: approved.clone(), tries: 0 };
    let project_moved = format!("{BOT} is not a fast-forward of main (tip t); nothing moved");
    assert!(merge_landing_kept(None, &project_moved).is_none(), "no approval in hand carries nothing");
    let kept = merge_landing_kept(Some(&landing), &project_moved).unwrap();
    assert_eq!((kept.tries, kept.approved), (1, approved.clone()), "a moved project branch is the ticket's to settle under the approval");
    let twice = MergeLanding { approved: approved.clone(), tries: MERGE_LANDING_TRIES };
    assert!(merge_landing_kept(Some(&twice), &project_moved).is_none(), "at the bound the ticket asks a person again");
    for other in [
        format!("{BOT} moved from c1 to c9 after the verifications; open a new merge ticket"),
        "this declaration names builtin.release-check, which this control plane does not know; land the control change first or in the same task".to_owned(),
        "cannot move refs/heads/main from a to b (the branch tip changed while landing): the target tip moved".to_owned(),
    ] {
        assert!(merge_landing_kept(Some(&landing), &other).is_none(), "{other}: only a moved project branch is carried");
    }
    let pass = |first: bool, outcomes: Vec<RebaseOut>| MergeBrought { outcomes, first_pass: first };
    assert!(merge_brought_the_approved(&pass(true, vec![out("knowledge", "rebased", "c1", Some("c2"), "t")]), &landing), "a clean first pass from the approved commit is the approved work");
    assert!(merge_brought_the_approved(&pass(true, vec![out("knowledge", "up-to-date", "c1", None, "t")]), &landing), "so is one that found it on the target's line already");
    assert!(!merge_brought_the_approved(&pass(false, vec![out("knowledge", "rebased", "c1", Some("c2"), "t")]), &landing), "a pass that came after a conflict's round, a stop or a failed step is not the approved work alone");
    assert!(!merge_brought_the_approved(&pass(true, vec![out("knowledge", "rebased", "c9", Some("c2"), "t")]), &landing), "a branch that had moved on is a later tip");
    for outcome in ["conflict", "unresolved", "error"] {
        assert!(!merge_brought_the_approved(&pass(true, vec![out("knowledge", outcome, "c1", None, "t")]), &landing), "{outcome}: nothing is landed over it");
    }
    let two = MergeLanding { approved: BTreeMap::from([("knowledge".to_owned(), "c1".to_owned()), ("app".to_owned(), "a1".to_owned())]), tries: 0 };
    assert!(merge_brought_the_approved(&pass(true, vec![out("knowledge", "rebased", "c1", Some("c2"), "t"), out("app", "up-to-date", "a1", None, "t0")]), &two), "every repository, each from its approved commit");
    assert!(!merge_brought_the_approved(&pass(true, vec![out("knowledge", "rebased", "c1", Some("c2"), "t")]), &two), "a repository that did not answer is not landed over");
    assert!(!merge_brought_the_approved(&pass(true, vec![out("knowledge", "rebased", "c1", Some("c2"), "t"), out("app", "rebased", "a2", Some("a3"), "t0")]), &two), "nor one that started from another commit");
    assert!(!merge_brought_the_approved(&MergeBrought { outcomes: Vec::new(), first_pass: true }, &landing), "no repository answered");
}

#[test]
fn a_refusal_tells_a_person_what_the_ticket_then_tried() {
    let brought = MergeBrought { outcomes: vec![out("knowledge", "rebased", "c1", Some("c2"), "t"), out("app", "up-to-date", "a1", None, "t0")], first_pass: true };
    let said = merge_refusal_reason(&format!("{BOT} is not a fast-forward of main (tip t); nothing moved"), BOT, &brought);
    for words in [
        format!("{BOT} is not a fast-forward of main (tip t); nothing moved"),
        format!("the ticket then brought {BOT} up to date itself"),
        "knowledge: rebased c1 onto t as c2".to_owned(),
        "app: stands at a1, on the project branch's line already".to_owned(),
        "the project's verifications ran again on the candidate it pinned".to_owned(),
    ] {
        assert!(said.contains(&words), "{words}:\n{said}");
    }
    assert_eq!(merge_brought_words(BOT, &MergeBrought { outcomes: Vec::new(), first_pass: true }), format!("the ticket then brought {BOT} up to date itself"));
    let later = merge_brought_words(BOT, &MergeBrought { outcomes: vec![out("knowledge", "rebased", "c1", Some("c2"), "t")], first_pass: false });
    assert!(later.contains(&format!("the ticket then brought {BOT} up to date itself, after an earlier pass stopped for a conflict or a person (knowledge: rebased c1 onto t as c2)")), "{later}");
}

#[test]
fn the_merge_run_lands_under_an_approval_only_the_candidate_it_brought_up_to_date_from_the_approved_work() {
    assert_eq!(PATCH_MERGE_LANDS_BROUGHT, "merge-v4-lands-brought");
    let source = include_str!("merge.rs");
    let reads: Vec<&str> = source.lines().filter(|l| l.contains("ctx.patched(PATCH_MERGE_LANDS_BROUGHT)")).collect();
    assert_eq!(reads, vec!["        let lands_brought = ctx.patched(PATCH_MERGE_LANDS_BROUGHT);"], "the marker is read once, where a run takes its shape: a run that began before it keeps asking again: {reads:#?}");
    let lines: Vec<&str> = source.lines().collect();
    let indent = |l: &str| l.len() - l.trim_start().len();
    let asks: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains("wait_reason, WaitKind::Approval).await?")).map(|(i, _)| i).collect();
    assert_eq!(asks.len(), 1, "the run asks for its approval in one place: {asks:?}");
    let guard = lines[..asks[0]].iter().rposition(|l| l.trim() == "if landing.is_none() {").expect("the approval wait stands behind the landing in hand");
    assert!(lines[guard + 1..asks[0]].iter().all(|l| indent(l) > indent(lines[guard])), "nothing closes that block before the ask:\n{}", lines[guard..=asks[0]].join("\n"));
    let taken: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.trim() == "landing = Some(MergeLanding { approved: changed.clone(), tries: 0 });").map(|(i, _)| i).collect();
    assert_eq!(taken.len(), 1, "the landing is taken in one place: {taken:?}");
    assert!(taken[0] > asks[0], "after a person approved");
    assert_eq!(lines[taken[0] - 1].trim(), "if lands_brought {", "and only on a run that took this shape: {}", lines[taken[0] - 1]);
    assert!(lines[asks[0]..taken[0]].iter().any(|l| l.trim() == "if !reds.is_empty() {"), "a red candidate never gives a landing");
    let red = lines.iter().position(|l| l.trim() == "if up_to_date && !reds.is_empty() {").expect("the red candidate's path");
    assert_eq!(lines[red + 1].trim(), "landing = None;", "a red candidate drops the landing in hand before the fix flow: {}", lines[red + 1]);
    assert!(lines[red + 2].trim_start().starts_with("match Self::fix_red_candidate("), "which asks a person again: {}", lines[red + 2]);
    for (words, why) in [
        ("landing = merge_landing_kept(landing.as_ref(), &said);", "the refusal decides whether the approval stays in hand"),
        ("if landing.as_ref().is_some_and(|l| !merge_brought_the_approved(&b, l)) {", "and what the ticket brought up to date decides whether it still is the approved work"),
    ] {
        let found: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.trim() == words).map(|(i, _)| i).collect();
        assert_eq!(found.len(), 1, "{why}: {found:?}");
    }
}

fn declared(f: &Fixture, store: &crate::store::Store) {
    std::fs::write(f.main.join("sandbar.project"), "version = 1\nname = \"demo\"\n[[repositories]]\nid = \"knowledge\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n").unwrap();
    std::os::unix::fs::symlink("knowledge/sandbar.project", f.d.join("sandbar.project")).unwrap();
    store.upsert_project("demo", &f.d.to_string_lossy()).unwrap();
}

#[test]
fn a_merge_ticket_whose_candidate_moves_gets_its_description_written_again_for_the_new_candidate() {
    let f = fixture("merge-description-refreshed", &BRANCH_WORK, &MAIN_WORK);
    let (store, ctx, row) = ticket(&f);
    declared(&f, &store);
    store.set_desc(&row.id, &crate::api::merge_description_of(&store, "demo", &row.worktrees)).unwrap();
    let opened = store.task(&row.id).unwrap().unwrap().desc;
    assert!(opened.starts_with("Tasks the candidate carries:\n- 261213-abcD: notes/one.md\n"), "a task with no row yet is listed by its first commit's subject: {opened}");
    assert!(opened.contains(&format!("\nCandidate commit per repository:\n- knowledge: {} bot/nightwatch -> main\n\n", f.bot)), "{opened}");

    store.insert_task(&crate::store::TaskRow { id: "261213-abcD".into(), title: "The carried task".into(), owner: None, worktrees: json!([]), ..row.clone() }).unwrap();
    let first = crate::activities::Acts::merge_sync_step(&ctx, rebase_in(&f, &f.bot, 1), BOT, &row).unwrap();
    let candidate = first.new_commit.clone().expect("the rebased tip");
    let after = store.task(&row.id).unwrap().unwrap().desc;
    assert!(after.starts_with("Tasks the candidate carries:\n- 261213-abcD: The carried task\n"), "the list is written again for the new candidate: {after}");
    assert!(after.contains(&format!("\nCandidate commit per repository:\n- knowledge: {candidate} bot/nightwatch -> main\n\n")), "and names the new candidate: {after}");
    assert!(!after.contains(&f.bot), "the opening candidate is gone from the description: {after}");
    assert!(after.ends_with(&crate::api::merge_rule(BOT)), "the rule paragraph stays last: {after}");
    assert_eq!(store.task(&row.id).unwrap().unwrap().worktrees[0]["merge_source_commit"], json!(candidate), "the row's candidate is the one the description names");
}
