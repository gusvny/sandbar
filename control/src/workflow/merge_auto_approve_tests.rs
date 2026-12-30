use super::*;

fn target(id: &str, commit: &str) -> RepoTarget {
    RepoTarget { id: id.into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: commit.into(), worktree: format!("/tmp/{id}") }
}

fn input() -> TaskInput {
    TaskInput {
        task: "261222-Ogrd".into(), project: "p".into(), workspace: "/tmp".into(),
        title: "merge bot/nightwatch".into(), desc: "d".into(), spec_files: Vec::new(),
        repos: vec![target("app", "main-app"), target("knowledge", "main-knowledge")],
        base_branches: BTreeMap::from([("app".into(), "main".into()), ("knowledge".into(), "main".into())]),
        merge_sources: BTreeMap::from([("app".into(), "bot/nightwatch".into()), ("knowledge".into(), "bot/nightwatch".into())]),
        merge_commits: BTreeMap::from([("app".into(), "bot-app".into()), ("knowledge".into(), "bot-knowledge".into())]),
        verifications: vec![
            ("control-tests".into(), "app".into(), "./verify.sh".into()),
            ("frontmatter".into(), "knowledge".into(), String::new()),
            ("no-secrets".into(), "*".into(), String::new()),
        ],
        verification_tools: BTreeMap::from([
            ("frontmatter".into(), "builtin.frontmatter".into()),
            ("no-secrets".into(), "builtin.no-secrets".into()),
        ]),
        verification_timeouts: BTreeMap::new(),
        verification_runtimes: BTreeMap::new(),
        history: Value::Null, run_dir: "/tmp/run".into(), approve: Some("landing".into()),
        role: "developer".into(), role_prompt: String::new(), model: "m".into(), fallback: Vec::new(), thinking: "medium".into(), permission: "workspace-write".into(),
        reviewer: None, rework_limit: crate::types::DEFAULT_REWORK_LIMIT, review_timeout: None,
        review_stall_s: crate::types::DEFAULT_REVIEW_STALL_S, review_token_budget: crate::types::DEFAULT_REVIEW_TOKEN_BUDGET,
        review_turn_budget: crate::types::DEFAULT_REVIEW_TURN_BUDGET, agent_timeout: None,
        agent_stall_s: crate::types::DEFAULT_AGENT_STALL_S, agent_token_budget: crate::types::DEFAULT_AGENT_TOKEN_BUDGET,
        agent_turn_budget: crate::types::DEFAULT_AGENT_TURN_BUDGET, review_note: None,
        reattach: None,
    }
}

fn receipts(verdicts: &[(&str, &str, &str)]) -> BTreeMap<String, Value> {
    verdicts.iter().map(|(item, repo, verdict)| (format!("verify:{item}:{repo}"), json!({"verdict": verdict}))).collect()
}

const GREEN: [(&str, &str, &str); 4] = [("control-tests", "app", "green"), ("frontmatter", "knowledge", "green"), ("no-secrets", "app", "green"), ("no-secrets", "knowledge", "green")];

fn answer(on: bool, fix_in_flight: &[&str]) -> MergeAutoApproveOut {
    MergeAutoApproveOut { on, fix_in_flight: fix_in_flight.iter().map(|s| s.to_string()).collect() }
}

#[test]
fn the_setting_off_leaves_a_ticket_waiting_and_on_approves_only_a_candidate_whose_every_verification_is_green() {
    let input = input();
    let changed = input.merge_commits.clone();
    let green = receipts(&GREEN);
    let all_green = merge_wait_verifications(&input, &changed, Some(&green));
    assert_eq!(all_green.len(), 4, "every run the ticket declared is before the rule: {all_green:?}");
    assert!(all_green.iter().all(|(_, _, status)| status == "green"), "and each is green: {all_green:?}");
    assert!(!merge_auto_approves(&answer(false, &[]), &[], Some(&all_green)), "off, the default, the ticket waits for a person as before");
    assert!(merge_auto_approves(&answer(true, &[]), &[], Some(&all_green)), "on, a clean candidate is approved on its own");
    assert!(merge_auto_approves(&answer(true, &[]), &[], Some(&all_green)), "with no fix task in flight: approved");
    assert!(!merge_auto_approves(&answer(true, &[]), &["control-tests".to_owned()], Some(&all_green)), "a red in hand leaves the ticket to a person");
    assert!(!merge_auto_approves(&answer(true, &["261222-fix1"]), &[], Some(&all_green)), "a fix task of the ticket still in flight leaves the ticket to a person");
    assert!(!merge_auto_approves(&answer(true, &[]), &[], None), "no receipts at all is no green");

    let not_run = receipts(&[("control-tests", "app", "green"), ("frontmatter", "knowledge", "not run"), ("no-secrets", "app", "green"), ("no-secrets", "knowledge", "green")]);
    let not_run = merge_wait_verifications(&input, &changed, Some(&not_run));
    assert!(!merge_auto_approves(&answer(true, &[]), &[], Some(&not_run)), "an item that was not run is no green: {not_run:?}");
    let unmeasured = receipts(&[("control-tests", "app", "green"), ("frontmatter", "knowledge", "green"), ("no-secrets", "app", "green")]);
    let unmeasured = merge_wait_verifications(&input, &changed, Some(&unmeasured));
    assert!(!merge_auto_approves(&answer(true, &[]), &[], Some(&unmeasured)), "an item with no receipt is no green: {unmeasured:?}");
    let red = receipts(&[("control-tests", "app", "red"), ("frontmatter", "knowledge", "green"), ("no-secrets", "app", "green"), ("no-secrets", "knowledge", "green")]);
    let red = merge_wait_verifications(&input, &changed, Some(&red));
    assert!(!merge_auto_approves(&answer(true, &[]), &[], Some(&red)), "a red verification leaves the ticket to a person: {red:?}");
    let bare = TaskInput { verifications: Vec::new(), ..input };
    assert_eq!(merge_wait_verifications(&bare, &changed, Some(&green)), Vec::new(), "a project that declares no verification has none to be green");
    assert!(merge_auto_approves(&answer(true, &[]), &[], Some(&[])), "every declared verification, none, is green: nothing was bypassed");
}

#[test]
fn the_approval_wait_reads_the_setting_behind_its_own_marker_and_latches_the_setting_s_approve_before_it_waits() {
    assert_eq!(PATCH_MERGE_AUTO_APPROVE, "merge-v7-auto-approve");
    let source = include_str!("merge.rs");
    let reads: Vec<&str> = source.lines().filter(|l| l.contains("PATCH_MERGE_AUTO_APPROVE")).map(str::trim).collect();
    assert_eq!(reads, vec!["pub(crate) const PATCH_MERGE_AUTO_APPROVE: &str = \"merge-v7-auto-approve\";", "if kind == WaitKind::Approval && ctx.patched(PATCH_MERGE_AUTO_APPROVE) && Self::auto_approved(ctx, input, changed, green).await? {"], "the marker is read once, at the approval wait alone: an execution that began before it waits as it recorded, and no rework, rebase or round wait approves anything: {reads:#?}");
    let lines: Vec<&str> = source.lines().map(str::trim).collect();
    let read = lines.iter().position(|l| l.starts_with("if kind == WaitKind::Approval && ctx.patched(PATCH_MERGE_AUTO_APPROVE)")).expect("the marker's read");
    let asks: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains("Self::auto_approved(")).map(|(i, _)| i).collect();
    assert_eq!(asks, vec![read], "the setting is asked once in the file, from the approval wait alone: {asks:?}");
    let executes: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains("Acts::merge_auto_approve,")).map(|(i, _)| i).collect();
    assert_eq!(executes.len(), 1, "through one activity, scheduled nowhere else: {executes:?}");
    let helper = lines.iter().position(|l| l.starts_with("async fn auto_approved(")).expect("the asking");
    let helper_end = (helper + 1..lines.len()).find(|&i| lines[i] == "}").expect("the asking's end");
    assert!(helper < executes[0] && executes[0] < helper_end, "the activity is scheduled inside the asking alone: {helper} {executes:?} {helper_end}");
    assert!(!lines[helper..helper_end].iter().any(|l| l.contains("wait_condition") || l.contains("timer(")), "the asking waits for nothing: a setting that cannot be read is a person's wait, not a poll");
    for words in ["Ok(a) => a,", "Err(ActivityExecutionError::Cancelled(e)) => return Err(Cancelled { during: \"approval\".into(),", "return Ok(false);", "Ok(merge_auto_approves(&answer, &reds, verifications.as_deref()))"] {
        assert!(lines.iter().any(|l| l.contains(words)), "the asking carries {words:?}");
    }
    assert!(!source.contains("deprecate_patch") && !source.contains("continue_as_new"), "the marker is not deprecated in this change and nothing continues as new");
}

#[test]
fn the_approve_is_recorded_under_the_setting_s_name_and_the_history_signs_with_it() {
    let d = auto_approve_decision();
    assert_eq!(d, Decision { decision: "approve".into(), reason: None, actor: Some(crate::settings::AUTO_APPROVE_MERGES.to_owned()) });
    assert_eq!(d.actor.as_deref(), Some("auto_approve_merges"), "the actor is the setting, neither a person's signature nor a bot's approve");
    let record = crate::activities::approval_record(&d);
    assert_eq!(record, json!({"decision": "approve", "reason": null, "actor": "auto_approve_merges"}), "the approval row's result names the setting");
    let row = crate::store::ActivityRow {
        id: 1, task_id: "t".into(), kind: "approval".into(), round: Some(1), started_at: String::new(),
        elapsed_s: Some(0.0), tokens: None, turns: None, status: Some("approved".into()),
        result: Some(record.clone()), attempts: None, reason: None, attempt: Some(1),
    };
    assert_eq!(crate::activities::approved_by(&[row.clone()]).as_deref(), Some("auto_approve_merges"), "the history's approved_by is the setting");
    let meta = crate::history::HistoryMeta { approved_by: crate::activities::approved_by(&[row]), include_facts: true, ..crate::history::HistoryMeta::default() };
    let md = crate::history::history_front_matter(&meta);
    assert!(md.contains("approved_by: auto_approve_merges\n"), "the history file names the setting as the actor: {md}");
}

fn task(id: &str, owner: Option<&str>, close_state: Option<&str>) -> crate::store::TaskRow {
    crate::store::TaskRow {
        id: id.into(), project: "p".into(), created_by: "host".into(), owner: owner.map(str::to_owned), created_at: crate::store::now(), tags: json!([]), title: "t".into(), desc: "".into(),
        spec_files: json!([]), model_overrides: json!({}), workflow: "quickdev".into(), workflow_id: Some(format!("wf-{id}")), worktrees: json!([]), rounds: 0, close_state: close_state.map(str::to_owned),
        modified_at: crate::store::now(), interrupts: 0, bases: json!({}),
    }
}

fn store_with_fix(fix: &str, owner: Option<&str>, close_state: Option<&str>) -> crate::store::Store {
    let dir = crate::test_dir(&format!("auto-approve-{fix}"));
    std::fs::create_dir_all(&dir).unwrap();
    let s = crate::store::Store::open(&dir).unwrap();
    s.insert_task(&task("261222-Ogrd", None, None)).unwrap();
    s.insert_task(&task(fix, owner, close_state)).unwrap();
    let act = s.start_activity("261222-Ogrd", "fix", Some(1)).unwrap();
    s.set_activity_result(act, &json!({"task": fix, "status": "green"})).unwrap();
    s
}

#[test]
fn the_activity_reads_the_setting_and_lists_the_fix_tasks_of_the_ticket_that_are_not_settled() {
    let s = store_with_fix("261222-fix1", Some("nightwatch"), None);
    assert_eq!(crate::activities::merge::auto_approve_of(&s, "261222-Ogrd"), MergeAutoApproveOut { on: false, fix_in_flight: Vec::new() }, "a fresh store keeps the setting off, and nothing else is read");
    crate::settings::Settings { auto_approve_merges: true, ..crate::settings::Settings::default() }.keep(&s).unwrap();
    assert_eq!(crate::activities::merge::auto_approve_of(&s, "261222-Ogrd"), MergeAutoApproveOut { on: true, fix_in_flight: vec!["261222-fix1".into()] }, "on, with the bot's fix task still running: in flight");
    assert_eq!(crate::activities::merge::auto_approve_of(&s, "261222-other"), MergeAutoApproveOut { on: true, fix_in_flight: Vec::new() }, "another ticket's fix tasks are not this ticket's");
    for (owner, close) in [("nightwatch", "completed"), ("host", "canceled"), ("nightwatch", "canceled")] {
        let s = store_with_fix(&format!("261222-{close}"), Some(owner), Some(close));
        crate::settings::Settings { auto_approve_merges: true, ..crate::settings::Settings::default() }.keep(&s).unwrap();
        assert_eq!(crate::activities::merge::auto_approve_of(&s, "261222-Ogrd").fix_in_flight, Vec::<String>::new(), "a fix task closed as {close} is none in flight");
    }
    let s = store_with_fix("261222-handed", None, None);
    crate::settings::Settings { auto_approve_merges: true, ..crate::settings::Settings::default() }.keep(&s).unwrap();
    assert_eq!(crate::activities::merge::auto_approve_of(&s, "261222-Ogrd").fix_in_flight, Vec::<String>::new(), "a fix task handed back to a person is none in flight");
    let dir = crate::test_dir("auto-approve-gone");
    std::fs::create_dir_all(&dir).unwrap();
    let s = crate::store::Store::open(&dir).unwrap();
    s.insert_task(&task("261222-Ogrd", None, None)).unwrap();
    let act = s.start_activity("261222-Ogrd", "fix", Some(1)).unwrap();
    s.set_activity_result(act, &json!({"task": "261222-gone"})).unwrap();
    crate::settings::Settings { auto_approve_merges: true, ..crate::settings::Settings::default() }.keep(&s).unwrap();
    assert_eq!(crate::activities::merge::auto_approve_of(&s, "261222-Ogrd").fix_in_flight, vec!["261222-gone".to_owned()], "a fix task whose state cannot be read counts as in flight: the ticket asks a person");
}
