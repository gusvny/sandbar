use super::*;

use crate::review::ReviewTracker;
use std::collections::VecDeque;

const TASK: &str = "261213-xnRf";
const DEV: &str = "/tmp/ws/.sandbar/runs/261213-xnRf";
const SPEC: &str = "make the suite and the review start together";

fn target(id: &str, base: &str, worktree: &str) -> RepoTarget {
    RepoTarget { id: id.into(), branch: "bot/Otter".into(), mode: "fast-forward".into(), base_commit: base.into(), worktree: worktree.into() }
}

fn input(limit: i64) -> TaskInput {
    TaskInput {
        task: TASK.into(), project: "sandbar".into(), workspace: "/tmp/ws".into(), title: "the order".into(), desc: SPEC.into(), spec_files: Vec::new(),
        repos: vec![target("app", "base-app", &format!("{DEV}/{TASK}-app")), target("knowledge", "base-know", &format!("{DEV}/{TASK}-knowledge"))],
        base_branches: BTreeMap::from([("app".into(), "bot/Otter".into()), ("knowledge".into(), "bot/Otter".into())]),
        merge_sources: BTreeMap::new(), merge_commits: BTreeMap::new(),
        verifications: vec![("control-tests".into(), "app".into(), "./verify.sh".into()), ("no-secrets".into(), "*".into(), String::new()), ("frontmatter".into(), "knowledge".into(), String::new())],
        verification_tools: BTreeMap::from([("no-secrets".into(), "builtin.no-secrets".into()), ("frontmatter".into(), "builtin.frontmatter".into())]),
        verification_timeouts: BTreeMap::new(), verification_runtimes: BTreeMap::new(),
        history: Value::Null, run_dir: format!("{DEV}/run"), approve: Some("landing".into()),
        role: "developer".into(), role_prompt: String::new(), model: "m".into(), fallback: Vec::new(), thinking: "medium".into(), permission: "workspace-write".into(),
        reviewer: Some(reviewer()), rework_limit: limit, review_timeout: None,
        review_stall_s: DEFAULT_REVIEW_STALL_S, review_token_budget: DEFAULT_REVIEW_TOKEN_BUDGET, review_turn_budget: DEFAULT_REVIEW_TURN_BUDGET, agent_timeout: None,
        agent_stall_s: DEFAULT_AGENT_STALL_S, agent_token_budget: DEFAULT_AGENT_TOKEN_BUDGET, agent_turn_budget: DEFAULT_AGENT_TURN_BUDGET, review_note: None,
        reattach: None,
    }
}

fn measured(input: &TaskInput) -> TaskInput {
    TaskInput {
        repos: input.repos.iter().map(|r| target(&r.id, &r.base_commit, &format!("{DEV}/{}/{TASK}-{}.measured", crate::types::MEASURED_TREES_DIR, r.id))).collect(),
        ..input.clone()
    }
}

fn reviewer() -> ReviewerRole {
    ReviewerRole { id: "reviewer".into(), prompt: String::new(), model: "m".into(), fallback: Vec::new(), thinking: "medium".into(), permission: "read-only".into(), agent: "pi".into() }
}

fn finding(blocking: bool, title: &str) -> ReviewFinding {
    ReviewFinding {
        blocking,
        file: "control/src/workflow/quickdev.rs".into(),
        line: 10,
        title: title.into(),
        detail: "the suite reads the developer's worktree".into(),
        spec_quote: "never on the developer's worktree".into(),
        reproduction: "start a rework while the review runs".into(),
    }
}

fn note(title: &str) -> ReviewNote {
    ReviewNote { file: "README.md".into(), line: 1, title: title.into(), detail: "a better name".into(), spec_quote: String::new(), reproduction: String::new() }
}

#[derive(Debug, Clone)]
enum Step {
    Review(Vec<ReviewFinding>, Vec<ReviewNote>),
    ReviewStops(&'static str),
    ReviewStalls,
    Item(&'static str, &'static str),
    ItemErrors(&'static str),
    ItemStops(&'static str),
    ItemLost(&'static str, &'static str),
    Rework(bool),
}

#[derive(Default)]
struct Fake {
    log: Vec<String>,
    script: VecDeque<Step>,
    runs: Vec<VerificationRun>,
    in_flight: usize,
    reviews: i64,
    review_inputs: Vec<ReviewIn>,
    briefs: Vec<String>,
    rulings: VecDeque<bool>,
    interrupts: i64,
    rework_rounds: Vec<i64>,
    resumed_rounds: i64,
    unmeasured: bool,
}

fn canceled(reason: &str) -> RunResult {
    RunResult { close_state: "canceled".into(), reason: Some(reason.into()), landed: Vec::new(), history_error: None }
}

impl RoundHost for Fake {
    async fn await_slot(&mut self, _input: &TaskInput, round: i64, rework: bool) -> Result<(), Cancelled> {
        self.log.push(format!("slot for round {round} (rework {rework})"));
        Ok(())
    }

    async fn slot_queue(&mut self, _input: &TaskInput) -> Result<Option<String>, Cancelled> {
        Ok(None)
    }

    async fn slot_release(&mut self, _input: &TaskInput) -> Result<(), Cancelled> {
        Ok(())
    }

    async fn run_agent(&mut self, _input: AgentIn) -> Result<AgentOut, ActivityExecutionError> {
        panic!("a rework round is scripted through its answer")
    }

    async fn wait_ruling(&mut self, _input: &TaskInput, reason: String, _token_ids: Vec<String>, wait: Wait) -> Result<WaitEnd, Cancelled> {
        self.log.push(format!("wait {:?}: {}", wait.kind, reason.lines().next().unwrap_or("")));
        Ok(if self.rulings.pop_front().expect("the test scripts each ruling") {
            WaitEnd::Taken(Decision { decision: "continue".into(), reason: None, actor: None })
        } else {
            WaitEnd::Closed(canceled("rejected by the person"))
        })
    }

    async fn interrupted(&mut self, _input: &TaskInput, kind: &str, round: i64, why: &str, cause: RoundCause) -> Result<i64, Cancelled> {
        self.log.push(format!("interrupted {kind} round {round} ({cause:?}): {why}"));
        Ok(self.interrupts)
    }

    async fn preserve_wip(&mut self, _input: &TaskInput, _why: &str) -> Result<(), Cancelled> {
        Ok(())
    }

    async fn preserve_report(&mut self, _input: &TaskInput, _status: &str, _summary: &str, _report: &Value, _agent_activity: Option<i64>) -> Result<(), Cancelled> {
        Ok(())
    }

    async fn close_canceled(&mut self, _input: &TaskInput, reason: String, _token_ids: Vec<String>) -> Result<RunResult, Cancelled> {
        self.log.push(format!("closed: {reason}"));
        Ok(canceled(&reason))
    }

    fn set_state(&mut self, state: &'static str, detail: &str) {
        self.log.push(format!("state {state}: {detail}"));
    }

    fn set_resuming(&mut self, state: &'static str, detail: &str, resuming: Resuming) {
        self.log.push(format!("resuming {state} (attempt {} of {}): {detail}", resuming.attempt, resuming.limit));
    }
}

impl MeasuringHost for Fake {
    async fn review_started(&mut self, input: ReviewIn) -> Result<(), Cancelled> {
        self.reviews += 1;
        self.review_inputs.push(input.clone());
        let tree = input.worktrees.first().map(|w| w.worktree.as_str()).unwrap_or("");
        let head = input.layout.lines().find(|l| l.contains("changed, HEAD")).map(|l| l.split("changed, HEAD ").nth(1).unwrap_or("").split(';').next().unwrap_or("").to_owned()).unwrap_or_default();
        self.log.push(format!("start review round {} in {} at {head} with {} receipt(s)", input.round, tree, input.verifications.len()));
        self.in_flight += 1;
        Ok(())
    }

    async fn item_started(&mut self, run: VerificationRun, input: VerifyIn) -> Result<(), Cancelled> {
        self.log.push(format!("start item {} in {} at {}", run.id, input.repo.worktree, input.commit));
        self.in_flight += 1;
        Ok(())
    }

    async fn rework_started(&mut self, brief: String, round: i64, _known_tokens: Vec<String>) -> Result<(), Cancelled> {
        let named = brief.lines().find(|l| l.starts_with("Verifications from") || l.starts_with("Review findings from")).unwrap_or("no red answer named");
        self.log.push(format!("start rework round {round}: {named}"));
        self.briefs.push(brief);
        self.rework_rounds.push(round);
        self.in_flight += 1;
        Ok(())
    }

    async fn answer(&mut self) -> Result<Option<Answer>, Cancelled> {
        if self.in_flight == 0 {
            return Ok(None);
        }
        let Some(step) = self.script.pop_front() else {
            panic!("{} answer(s) are still owed and the script has none left; what ran:\n{}", self.in_flight, self.log.join("\n"));
        };
        self.in_flight -= 1;
        let review = |status: &str, findings: Vec<ReviewFinding>, notes: Vec<ReviewNote>, report: Value, fake: &Self| {
            Answer::Review(Ok(ReviewOut { status: status.into(), findings, notes, report, session: String::new(), token_id: format!("review-{}", fake.reviews), activity_id: 0, round: fake.reviews }))
        };
        Ok(Some(match step {
            Step::Review(findings, notes) => {
                self.log.push(format!("answer review done: {} finding(s), {} blocking, {} note(s)", findings.len(), findings.iter().filter(|f| f.blocking).count(), notes.len()));
                review("done", findings, notes, json!({"summary": "looked at it"}), self)
            }
            Step::ReviewStops(error) => {
                self.log.push(format!("answer review stops: {error}"));
                review("failed", Vec::new(), Vec::new(), json!({"error": error}), self)
            }
            Step::ReviewStalls => {
                self.log.push("answer review stalls".to_owned());
                review("failed", Vec::new(), Vec::new(), json!({"wait_reason": stall_reason(300)}), self)
            }
            Step::Item(id, verdict) => {
                let run = self.runs.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("no verification item {id}")).clone();
                self.log.push(format!("answer item {id} {verdict}"));
                Answer::Item(run, Ok(VerifyOut { receipt: json!({"verdict": verdict, "tree": "tree-of-the-commit"}), activity_id: 0, elapsed_s: 1.5 }))
            }
            Step::ItemErrors(id) => {
                let run = self.runs.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("no verification item {id}")).clone();
                self.log.push(format!("answer item {id} no receipt (Payload conversion failed: Encoding error: activity Heartbeat timeout)"));
                Answer::Item(run, Err(activity_failure("activity Heartbeat timeout")))
            }
            Step::ItemStops(id) => {
                let run = self.runs.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("no verification item {id}")).clone();
                self.log.push(format!("answer item {id} stopped from outside"));
                Answer::Item(run, Ok(VerifyOut { receipt: json!({"verdict": crate::builtin::NOT_RUN, "tree": "tree-of-the-commit", "stopped": {"signal": 9, "how": "killed by signal 9 (SIGKILL)"}, "note": format!("{id}: stopped, not a result of the code: every run of it was stopped from outside while it ran (1), and no test result was read. Run the item again.")}), activity_id: 0, elapsed_s: 0.5 }))
            }
            Step::ItemLost(id, message) => {
                let run = self.runs.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("no verification item {id}")).clone();
                self.log.push(format!("answer item {id} lost: {message}"));
                Answer::Item(run, Err(activity_failure(message)))
            }
            Step::Rework(committed) => {
                self.log.push(format!("answer rework {}", if committed { "done, with a commit" } else { "without a change" }));
                let round = self.rework_rounds.last().copied().unwrap_or(1) + self.resumed_rounds;
                let out = committed.then(|| AgentOut { status: "done".into(), commit: Some("next-commit".into()), report: json!({"summary": "fixed", "verified": ["cargo test -p sandbar-ctl workflow::measuring"]}), session: String::new(), token_id: "rework-1".into(), activity_id: 0, round, rework: true });
                Answer::Rework(Ok(ReworkTurn { end: ReworkEnd::Ran(out), round, token_ids: Vec::new() }))
            }
        }))
    }
}

#[allow(clippy::too_many_arguments)]
async fn run(fake: &mut Fake, tracker: &mut ReviewTracker, input: &TaskInput, at: &TaskInput, changed: &BTreeMap<String, String>, review_active: bool, rework: bool, start: Start) -> (Measuring, Measured, i64, Vec<String>) {
    let mut agent_round = 1;
    let (m, end, tokens) = run_from(fake, tracker, input, at, changed, review_active, rework, start, &mut agent_round, true).await;
    (m, end, agent_round, tokens)
}

#[allow(clippy::too_many_arguments)]
async fn run_from(fake: &mut Fake, tracker: &mut ReviewTracker, input: &TaskInput, at: &TaskInput, changed: &BTreeMap<String, String>, review_active: bool, rework: bool, start: Start, agent_round: &mut i64, item_again: bool) -> (Measuring, Measured, Vec<String>) {
    let fallback = at.repos[0].clone();
    let plan = Measure {
        input,
        input_at: at,
        changed,
        runs: if matches!(start, Start::Rework(_)) { Vec::new() } else { verification_runs(at, changed, &fallback) },
        spec: SPEC.to_owned(),
        reviewer: &reviewer(),
        review_active,
        rework,
        rules: RoundRules { continue_round: true, infra_retry: true, round_queue: false, item_again, unmeasured: fake.unmeasured, review_continuity: false },
        start,
        conflict_review: None,
    };
    let mut m = Measuring::default();
    let mut tokens = Vec::new();
    let end = measure_with(fake, &plan, &mut m, tracker, &mut tokens, agent_round).await.unwrap();
    (m, end, tokens)
}

fn fake(script: Vec<Step>) -> Fake {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    Fake { runs: verification_runs(&at, &changed, &at.repos[0]), script: script.into(), unmeasured: true, ..Default::default() }
}

fn log(fake: &Fake, from: usize) -> Vec<String> {
    fake.log[from..].to_vec()
}

const TREE_APP: &str = "/tmp/ws/.sandbar/runs/261213-xnRf/measured/261213-xnRf-app.measured";
const TREE_KNOW: &str = "/tmp/ws/.sandbar/runs/261213-xnRf/measured/261213-xnRf-knowledge.measured";

#[tokio::test]
async fn step_2_first_round_every_item_runs_beside_the_review_not_after_it_on_the_control_plane_s_commit_and_never_on_the_developer_s_worktree() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let runs = verification_runs(&at, &changed, &at.repos[0]);
    assert_eq!(runs.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(), vec!["verify:control-tests:app", "verify:no-secrets:app", "verify:frontmatter:knowledge"], "process step 2 and the verifications table's first row: every item the project declares, on every repository the task changed, plus the item marked every-time");
    assert!(runs.iter().all(|r| r.repo.worktree.ends_with(".measured")), "nothing of the suite reads the developer's worktree");
    let mut fake = Fake {
        script: [Step::Item("control-tests", "green"), Step::Item("no-secrets", "green"), Step::Review(Vec::new(), Vec::new()), Step::Item("frontmatter", crate::builtin::NOT_RUN)].into(),
        runs: runs.clone(),
        ..Default::default()
    };
    let (m, end, _, tokens) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Green), "both answered green: {end:?}");
    assert_eq!(
        log(&fake, 0),
        vec![
            format!("start review round 1 in {TREE_APP} at commit-1 with 0 receipt(s)"),
            format!("start item control-tests in {TREE_APP} at commit-1"),
            "answer item control-tests green".to_owned(),
            format!("start item no-secrets in {TREE_APP} at commit-1"),
            "answer item no-secrets green".to_owned(),
            format!("start item frontmatter in {TREE_KNOW} at base-know"),
            "answer review done: 0 finding(s), 0 blocking, 0 note(s)".to_owned(),
            "answer item frontmatter not-run".to_owned(),
        ],
        "the review and the first item start together, before any answer; every item runs, beside the review and never after it"
    );
    assert_eq!(fake.briefs.is_empty(), true, "a green measuring asks for no rework");
    assert_eq!(m.green.len(), 3, "one receipt per item: {m:?}");
    assert_eq!((tracker.rounds, tracker.rework_rounds), (1, 0), "one review round, no rework");
    assert_eq!(tokens, vec!["review-1"], "the review's token is the close's to revoke");
    let _ = m;
}

#[tokio::test]
async fn step_3_the_review_starts_together_with_the_verify_on_the_control_plane_s_commit_and_before_any_receipt_exists() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let plan = Measure { input: &input, input_at: &at, changed: &changed, runs: Vec::new(), spec: SPEC.to_owned(), reviewer: &reviewer(), review_active: true, rework: true, rules: RoundRules::default(), start: Start::Measure, conflict_review: None };
    let review = review_input(&plan, 3, &[]);
    assert_eq!(review.round, 3, "each measuring is one review round");
    assert!(review.verifications.is_empty(), "the review is given no receipt: it judges by reading, and the suite is still running when it starts");
    assert_eq!(review.worktrees.iter().map(|w| w.worktree.as_str()).collect::<Vec<_>>(), vec![TREE_APP], "it reads the changed repository's measured tree, never the developer's worktree");
    assert_eq!(review.repos.len(), 2, "the layout names every repository of the task");
    assert_eq!(review.worktrees[0].base_commit, "base-app", "the diff base is the task's own base");
    assert!(review.layout.contains(&format!("app: worktree {TREE_APP}, branch bot/Otter, base base-app, changed, HEAD commit-1")), "{}", review.layout);
    assert!(review.layout.contains("unchanged") && !review.layout.contains(&format!("{DEV}/{TASK}-app,")), "no path names the developer's worktree: {}", review.layout);
    assert_eq!(review.spec, SPEC, "the spec, as the task states it");
    assert_eq!((review.role.as_str(), review.model.as_str(), review.permission.as_str()), ("reviewer", "m", "read-only"));
}

#[tokio::test]
async fn step_4_both_green_at_one_measuring_is_the_only_answer_that_goes_on_to_the_person() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let cases: Vec<(Vec<Step>, bool)> = vec![
        (vec![Step::Review(vec![finding(false, "a note that blocks nothing")], vec![note("naming")]), Step::Item("control-tests", "green"), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green")], true),
        (vec![Step::Review(vec![finding(true, "reads the developer's worktree")], Vec::new()), Step::Item("control-tests", "green"), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)], false),
        (vec![Step::Review(Vec::new(), Vec::new()), Step::Item("control-tests", "red"), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)], false),
    ];
    for (script, green) in cases {
        let mut tracker = ReviewTracker::default();
        let mut fake = fake(script);
        let (_, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
        assert_eq!(matches!(end, Measured::Green), green, "process step 4: only both green at one measuring waits for a person; notes never block, a blocking finding or a red receipt does: {end:?}");
    }
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::Review(Vec::new(), Vec::new()), Step::Item("control-tests", "green")]);
    let (_, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, false, true, Start::Measure).await;
    assert!(matches!(end, Measured::Green), "a project with no reviewer is measured by the suite alone");
}

#[tokio::test]
async fn step_2_an_item_whose_activity_lost_its_heartbeat_is_started_again_once_and_its_next_run_stands() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::ItemLost("control-tests", "activity Heartbeat timeout"), Step::Item("control-tests", "green"), Step::Item("no-secrets", "green"), Step::Review(Vec::new(), Vec::new()), Step::Item("frontmatter", crate::builtin::NOT_RUN)]);
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Green), "a lost heartbeat is the worker's or Temporal's doing, not the code's: {end:?}");
    assert_eq!(
        log(&fake, 0),
        vec![
            format!("start review round 1 in {TREE_APP} at commit-1 with 0 receipt(s)"),
            format!("start item control-tests in {TREE_APP} at commit-1"),
            "answer item control-tests lost: activity Heartbeat timeout".to_owned(),
            format!("start item control-tests in {TREE_APP} at commit-1"),
            "answer item control-tests green".to_owned(),
            format!("start item no-secrets in {TREE_APP} at commit-1"),
            "answer item no-secrets green".to_owned(),
            format!("start item frontmatter in {TREE_KNOW} at base-know"),
            "answer review done: 0 finding(s), 0 blocking, 0 note(s)".to_owned(),
            "answer item frontmatter not-run".to_owned(),
        ],
        "the item that got no receipt is started again at once, before the next one, and its next run is the one that counts (261221-gqfN)"
    );
    assert!(m.reds.is_empty() && m.green.len() == 3, "no red row, one receipt per item: {m:?}");
    assert_eq!(tracker.rework_rounds, 0, "no rework round opens for a lost heartbeat");
}

#[tokio::test]
async fn step_2_an_item_that_loses_its_heartbeat_again_is_red_the_second_time_as_before() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::ItemLost("control-tests", "activity Heartbeat timeout"), Step::ItemLost("control-tests", "activity Heartbeat timeout"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
    fake.unmeasured = false;
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Reworked { out: Some(_) }), "{end:?}");
    assert_eq!(fake.log.iter().filter(|l| l.starts_with("start item control-tests")).count(), 2, "twice, and no more:\n{}", fake.log.join("\n"));
    let lost = "no receipt (Payload conversion failed: Encoding error: activity Heartbeat timeout)";
    assert_eq!(m.reds, vec![format!("control-tests: {lost}")], "{m:?}");
    assert_eq!(tracker.rework_rounds, 1, "the second loss is a red row and opens the rework");
    assert!(fake.briefs[0].contains(&format!("1. control-tests (repository app): verdict red — {lost}")), "{}", fake.briefs[0]);
}

#[tokio::test]
async fn step_2_only_a_lost_heartbeat_starts_an_item_again_and_only_since_the_marker() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let cases: Vec<(bool, &'static str, usize)> = vec![(true, "cannot make the measured tree", 1), (true, "activity StartToClose timeout", 1), (false, "activity Heartbeat timeout", 1)];
    for (item_again, message, starts) in cases {
        let mut tracker = ReviewTracker::default();
        let mut fake = fake(vec![Step::ItemLost("control-tests", message), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
        fake.unmeasured = false;
        let mut agent_round = 1;
        let (m, end, _) = run_from(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure, &mut agent_round, item_again).await;
        assert!(matches!(end, Measured::Reworked { out: Some(_) }) && m.reds.len() == 1, "{message:?}, item_again {item_again}: {end:?} {m:?}");
        assert_eq!(fake.log.iter().filter(|l| l.starts_with("start item control-tests")).count(), starts, "{message:?}, item_again {item_again}: an execution that began before the marker, or a failure that is the code's or the host's own, is red at its first loss:\n{}", fake.log.join("\n"));
    }
    assert!(verify_runs_again(&activity_failure("activity Heartbeat timeout")), "Temporal's word for a lost heartbeat, which is also what a worker that died leaves");
    assert!(!verify_runs_again(&activity_failure("activity StartToClose timeout")) && !verify_runs_again(&activity_failure("cannot make the measured tree")), "a gate that outlived its own budget, and any other end, is a red row at once");
}

#[tokio::test]
async fn on_the_first_round_a_red_receipt_first_starts_the_rework_at_once_and_the_review_runs_on_to_its_end_and_stands_as_written() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::Item("control-tests", "red"), Step::Review(vec![finding(true, "reads the developer's worktree")], vec![note("naming")]), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
    let (m, end, round, tokens) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    let lines = log(&fake, 0);
    assert_eq!(
        lines,
        vec![
            format!("start review round 1 in {TREE_APP} at commit-1 with 0 receipt(s)"),
            format!("start item control-tests in {TREE_APP} at commit-1"),
            "answer item control-tests red".to_owned(),
            "start rework round 2: Verifications from the measuring in progress (every red item must be fixed):".to_owned(),
            format!("start item no-secrets in {TREE_APP} at commit-1"),
            "answer review done: 1 finding(s), 1 blocking, 1 note(s)".to_owned(),
            "answer item no-secrets green".to_owned(),
            format!("start item frontmatter in {TREE_KNOW} at base-know"),
            "answer item frontmatter green".to_owned(),
            "answer rework done, with a commit".to_owned(),
        ],
        "what a red answer does, row 1: the rework starts the moment the receipt answers red, before the review has answered; the review and the rest of the suite run on to their end beside it, on the commit"
    );
    assert!(matches!(end, Measured::Reworked { out: Some(_) }), "{end:?}");
    assert_eq!((tracker.rework_rounds, tracker.rounds), (1, 1), "one red measuring is one rework round, though both answered red");
    assert_eq!(tracker.latest, vec![finding(true, "reads the developer's worktree")], "a finished review's findings stand as written, for the fix to use");
    assert_eq!(tracker.latest_notes, vec![note("naming")]);
    assert_eq!(round, 2, "the rework round is the task's second agent round: the number it was given is the number it reports back, as the rework agent does unless an interruption bumped it");
    assert_eq!(m.reds.len(), 1, "{}", m.reds.join("; "));
    assert!(m.red_briefs[0].starts_with("control-tests (repository app): verdict red"), "{}", m.red_briefs[0]);
    assert_eq!(m.green.len(), 2, "the green receipts of the same measuring stand beside the red");
    assert_eq!(tokens, vec!["review-1"], "every token of the measuring is the close's to revoke");
    let brief = &fake.briefs[0];
    assert!(brief.starts_with(SPEC) && brief.contains("1. control-tests (repository app): verdict red"), "the brief hands the developer the red receipt:\n{brief}");
    assert!(!brief.contains("reads the developer's worktree"), "the review had not answered when the rework began; its findings are written on the task when they come:\n{brief}");
}

#[tokio::test]
async fn on_the_first_round_a_blocking_finding_first_starts_the_rework_at_once_and_the_suite_runs_on_to_its_end_and_its_receipts_stand() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::Review(vec![finding(true, "reads the developer's worktree")], Vec::new()), Step::Item("control-tests", "green"), Step::Item("no-secrets", "red"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    let lines = log(&fake, 0);
    assert_eq!(
        lines,
        vec![
            format!("start review round 1 in {TREE_APP} at commit-1 with 0 receipt(s)"),
            format!("start item control-tests in {TREE_APP} at commit-1"),
            "answer review done: 1 finding(s), 1 blocking, 0 note(s)".to_owned(),
            "start rework round 2: Review findings from the measuring in progress (all of them; the blocking ones must be fixed):".to_owned(),
            "answer item control-tests green".to_owned(),
            format!("start item no-secrets in {TREE_APP} at commit-1"),
            "answer item no-secrets red".to_owned(),
            format!("start item frontmatter in {TREE_KNOW} at base-know"),
            "answer item frontmatter green".to_owned(),
            "answer rework done, with a commit".to_owned(),
        ],
        "the rework starts at once on the finding; the suite runs on to its end on the commit, and every receipt of it stands"
    );
    assert!(matches!(end, Measured::Reworked { out: Some(_) }), "{end:?}");
    assert_eq!(tracker.rework_rounds, 1, "the suite's later red adds no second rework to the same measuring");
    assert_eq!(m.reds.len(), 1, "{}", m.reds.join("; "));
    assert_eq!(m.green.len(), 2);
    let brief = &fake.briefs[0];
    assert!(brief.contains("1. [blocking] reads the developer's worktree — control/src/workflow/quickdev.rs:10 — the suite reads the developer's worktree") && brief.contains("   spec: never on the developer's worktree") && brief.contains("   reproduction: start a rework while the review runs"), "the brief carries every finding, as the review wrote it:\n{brief}");
    assert!(brief.contains("Answer every finding in your final_report's finding_answers"), "and asks the developer to answer each one:\n{brief}");
    assert!(!brief.contains("verdict red"), "the suite had not answered when the rework began:\n{brief}");
}

#[tokio::test]
async fn step_1_the_developer_works_to_the_spec_in_the_task_s_worktree_and_hands_back_its_receipt() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    assert_ne!(at.repos[0].worktree, input.repos[0].worktree, "the measured trees are not the developer's worktrees");
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::Item("control-tests", "red"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
    let (_, end, _, tokens) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    let measuring: Vec<&String> = fake.log.iter().filter(|l| l.starts_with("start item") || l.starts_with("start review")).collect();
    assert!(measuring.iter().all(|l| l.contains(".measured")), "process step 1: the developer alone works in the task's worktree; every measuring step reads the control plane's tree:\n{}", fake.log.join("\n"));
    assert!(matches!(end, Measured::Reworked { out: Some(_) }), "the rework round's receipt is the developer's own report, handed back with the tree that lands");
    assert_eq!(tokens, vec!["review-1"], "what the measuring issued is the task's to revoke");
    let brief = &fake.briefs[0];
    assert!(brief.starts_with(SPEC), "process step 1: the round is given the spec as the task states it, and works to it");
    for words in ["write on your receipt what you ran and what you did not", "The tree that lands is measured once more before it lands"] {
        assert!(brief.contains(words), "what it hands back is a receipt: what changed, what it verified itself and what it did not; {words:?} is missing:\n{brief}");
    }
    let source = include_str!("measuring.rs");
    let started = source.lines().find(|l| l.trim_start().starts_with("let (input, repo, rules) = (self.input.clone(), self.rework_repo.clone(), self.rules);")).expect("the rework round is started on the task's own input");
    assert_eq!(started.trim(), "let (input, repo, rules) = (self.input.clone(), self.rework_repo.clone(), self.rules);", "process step 1: the rework round runs in the task's worktree (the input before its repositories were swapped for the measured trees), never in a measured one");
    assert!(source.contains("rework_repo: round_repo(repo, changed),"), "from the control plane's commit of that worktree");
    let lines: Vec<&str> = include_str!("quickdev.rs").lines().collect();
    let first = lines.iter().position(|l| l.contains("ctx.execute_activity(Acts::run_agent, AgentIn {")).expect("the first round");
    assert_eq!((lines[first + 1].trim(), lines[first + 3].trim()), ("task: task.clone(),", "repo: repo.clone(),"), "the first round runs in the task's own repository target");
}

#[tokio::test]
async fn a_rework_round_runs_nothing_of_the_control_plane_s_own_and_asks_the_developer_for_its_own_receipt() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::Review(vec![finding(true, "reads the developer's worktree")], Vec::new()), Step::Item("control-tests", "green"), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
    let (_, end, round, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Reworked { out: Some(_) }), "{end:?}");
    let lines = log(&fake, 0);
    let (starts, _) = lines.iter().enumerate().partition::<Vec<_>, _>(|(_, l)| l.starts_with("start review") || l.starts_with("start item"));
    let last_start = starts.last().map(|(i, _)| *i).unwrap();
    let rework_end = lines.iter().rposition(|l| l.starts_with("answer rework")).unwrap();
    assert!(rework_end == lines.len() - 1, "process step 2, a rework round, and the verifications table's second row: the control plane adds no check of its own after the rework's commit; the rework's own end is the measuring's last answer:\n{}", lines.join("\n"));
    assert!(last_start < rework_end && lines[last_start + 1..rework_end].iter().all(|l| l.starts_with("answer")), "and nothing of the control plane starts after it: what ran beside the rework was the measuring already in flight on the commit:\n{}", lines.join("\n"));
    assert!(lines.iter().any(|l| l.starts_with("start rework")) && lines.iter().filter(|l| l.starts_with("start review")).count() == 1, "one review and no second one for the rework's tree inside this measuring");
    assert_eq!(round, 2, "the rework round is numbered after the first developer round");
    let brief = &fake.briefs[0];
    for words in [
        "This is a rework round: the control plane adds no check of its own after your commit.",
        "it is written on the task when it comes, and stands as written",
        "Run the checks you judge relevant to your fix (the tests that touch what you changed, or part of a suite) and write on your receipt what you ran and what you did not.",
        "The tree that lands is measured once more before it lands, the whole suite and the review together.",
        "Do not widen the scope beyond the spec and these failures.",
    ] {
        assert!(brief.contains(words), "the brief says {words:?}:\n{brief}");
    }
    assert!(!brief.contains("Run the same verification commands again"), "the developer's choice stands in the whole suite's place:\n{brief}");
    assert!(brief.starts_with(SPEC), "the rework round is briefed from the spec, as the first round was");
}

#[tokio::test]
async fn every_rework_round_of_a_task_is_the_next_developer_round_so_it_keeps_the_handover_its_own_transcript_and_its_own_state_directory() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let mut changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut agent_round = 1;
    let red = |changed: &BTreeMap<String, String>| Fake {
        runs: verification_runs(&at, changed, &at.repos[0]),
        script: [Step::Item("control-tests", "red"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)].into(),
        ..Default::default()
    };
    let mut first = red(&changed);
    let (_, end, _) = run_from(&mut first, &mut tracker, &input, &at, &changed, true, true, Start::Measure, &mut agent_round, true).await;
    assert!(matches!(end, Measured::Reworked { out: Some(_) }), "{end:?}");
    assert_eq!(
        (first.rework_rounds.clone(), agent_round),
        (vec![2], 2),
        "the first rework of a task is its second developer round, never the first round's number again: the agent opens a round's handover, its transcript and its state directories by that number, and the rework reports the number it was given"
    );
    changed.insert("app".to_owned(), "commit-2".to_owned());
    let mut second = red(&changed);
    second.resumed_rounds = 1;
    let (_, end, _) = run_from(&mut second, &mut tracker, &input, &at, &changed, true, true, Start::Measure, &mut agent_round, true).await;
    assert!(matches!(end, Measured::Reworked { out: Some(_) }), "{end:?}");
    assert_eq!(
        (second.rework_rounds.clone(), agent_round),
        (vec![3], 4),
        "the measuring before landing counts on from the round the rework before it reported; one that infrastructure interrupted and resumed reports the round it ended on, and the next counts on from that"
    );
    changed.insert("app".to_owned(), "commit-3".to_owned());
    let mut by_word = Fake { script: [Step::Rework(true)].into(), ..Default::default() };
    let (_, end, _) = run_from(&mut by_word, &mut tracker, &input, &at, &changed, false, true, Start::Rework(rework_brief(SPEC, &[], &[])), &mut agent_round, true).await;
    assert!(matches!(end, Measured::Reworked { out: Some(_) }), "{end:?}");
    assert_eq!(
        by_word.log,
        vec!["start rework round 5: no red answer named".to_owned(), "answer rework done, with a commit".to_owned()],
        "a round that starts on a word and not on a red answer (one more after the limit, one more after a red landing, a rebase conflict's resolution) is the next developer round too, and nothing of the control plane's own runs beside it"
    );
    assert_eq!(agent_round, 5);
    let measuring = include_str!("measuring.rs");
    assert_eq!(measuring.matches("next_developer_round(agent_round)").count(), 2, "each place a rework is started takes the next number");
    assert_eq!(measuring.matches("*agent_round, tokens.clone()").count(), 0, "and no start passes the round it was given");
    assert!(!measuring.contains("st.agent_round, st.token_ids"), "no rework starts on the number it was handed: the resolution round that did is gone");
    let lines: Vec<&str> = include_str!("quickdev.rs").lines().collect();
    let resolving = lines.iter().position(|l| l.trim() == "Self::set(ctx, \"rework\", \"resolving the rebase conflict\");").expect("a rebase conflict's resolution round");
    assert!(
        lines[resolving + 1..resolving + 8].iter().any(|l| l.trim_start().starts_with("Self::rework_alone(ctx, &mut input, &task, &run_dir, &repo, resolution_spec,")),
        "so a resolution round, the limit's one more round and a red landing's one more round all start through the one place:\n{}",
        lines[resolving..resolving + 8].join("\n")
    );
}

#[tokio::test]
async fn the_last_tree_is_measured_once_more_before_it_lands_the_suite_and_the_review_together_as_on_the_first_round() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let mut changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::Review(vec![finding(true, "reads the developer's worktree")], Vec::new()), Step::Item("control-tests", "green"), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
    let (_, first, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(first, Measured::Reworked { .. }), "{first:?}");
    changed.insert("app".to_owned(), "commit-2".to_owned());
    let before = fake.log.len();
    fake.in_flight = 0;
    fake.script = [Step::Item("control-tests", "green"), Step::Item("no-secrets", "green"), Step::Review(Vec::new(), Vec::new()), Step::Item("frontmatter", "green")].into();
    let (m, last, _, tokens) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(last, Measured::Green), "both green at the measuring on the last tree: {last:?}");
    assert_eq!(
        log(&fake, before),
        vec![
            format!("start review round 2 in {TREE_APP} at commit-2 with 0 receipt(s)"),
            format!("start item control-tests in {TREE_APP} at commit-2"),
            "answer item control-tests green".to_owned(),
            format!("start item no-secrets in {TREE_APP} at commit-2"),
            "answer item no-secrets green".to_owned(),
            format!("start item frontmatter in {TREE_KNOW} at base-know"),
            "answer review done: 0 finding(s), 0 blocking, 0 note(s)".to_owned(),
            "answer item frontmatter green".to_owned(),
        ],
        "the verifications table's fourth row: after a rework round the whole set and the review start together on the tree that lands, as on the first round"
    );
    assert_eq!(tracker.rounds, 2, "a fix is never landed unreviewed: the last tree has its own review round");
    assert_eq!(m.green.len(), 3, "and its own receipts");
    assert_eq!(tokens, vec!["review-2"]);
}

#[tokio::test]
async fn at_the_measuring_before_landing_the_first_red_starts_the_rework_as_on_the_first_round_and_a_red_in_what_the_developer_chose_to_run_counts_as_red() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let mut changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::Item("control-tests", "red"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
    run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert_eq!(tracker.rework_rounds, 1);
    changed.insert("app".to_owned(), "commit-2".to_owned());
    let before = fake.log.len();
    fake.in_flight = 0;
    fake.script = [Step::Review(Vec::new(), Vec::new()), Step::Item("control-tests", "green"), Step::Item("no-secrets", "red"), Step::Item("frontmatter", "green"), Step::Rework(true)].into();
    let (m, last, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    let lines = log(&fake, before);
    let rework_at = lines.iter().position(|l| l.starts_with("start rework")).expect("the rework starts at once");
    assert!(lines[rework_at - 1].starts_with("answer item no-secrets red") && !lines[..rework_at].iter().any(|l| l.contains("frontmatter")), "what a red answer does, row 2: at the measuring before landing the first red starts the rework at once, and the suite runs on to its end beside it:\n{}", lines.join("\n"));
    assert!(matches!(last, Measured::Reworked { out: Some(_) }), "{last:?}");
    assert_eq!(tracker.rework_rounds, 2, "what a red answer does, row 3: a red in what the developer chose to run is red at the measuring before landing, and counts as a red round like any other");
    assert_eq!(m.reds.len(), 1, "nothing lands until both answered green at one measuring: {}", m.reds.join("; "));
}

#[tokio::test]
async fn the_count_that_stops_a_task_is_still_five() {
    assert_eq!(crate::types::DEFAULT_REWORK_LIMIT, 5, "the hard stop is five red rounds");
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let mut changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let rounds = 1..=5;
    for n in rounds {
        changed.insert("app".to_owned(), format!("commit-{n}"));
        let mut host = Fake { runs: verification_runs(&at, &changed, &at.repos[0]), script: [Step::Item("control-tests", "red"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)].into(), ..Default::default() };
        let (_, end, _, _) = run(&mut host, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
        assert!(matches!(end, Measured::Reworked { out: Some(_) }), "the {n}th red round still starts a rework at once: {end:?}");
    }
    assert_eq!(tracker.rework_rounds, 5);
    changed.insert("app".to_owned(), "commit-6".to_owned());
    let mut fake = Fake { runs: verification_runs(&at, &changed, &at.repos[0]), script: [Step::Item("control-tests", "red"), Step::Review(vec![finding(true, "still reads the worktree")], Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green")].into(), ..Default::default() };
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    let Measured::Limit { reason } = end else { panic!("the sixth red measuring asks a person: {end:?}") };
    assert!(!fake.log.iter().any(|l| l.starts_with("start rework")), "no rework starts past the count; the other answer still runs to its end:\n{}", fake.log.join("\n"));
    assert!(fake.log.iter().any(|l| l == "answer review done: 1 finding(s), 1 blocking, 0 note(s)") && fake.log.iter().any(|l| l == "answer item frontmatter green"), "both answers are in when the person is asked");
    assert!(reason.contains("verification still red after 5 rounds: control-tests:") && reason.contains("review still has blocking findings after 5 rounds") && reason.contains("- [blocking] still reads the worktree (control/src/workflow/quickdev.rs:10)"), "the wait names every red answer: {reason}");
    assert_eq!(tracker.rework_rounds, 5);
    assert_eq!(m.reds.len(), 1);
    assert_eq!(limit_reason(&Measuring::default(), &ReviewTracker::default(), 5), "", "nothing red, no reason to stop");
}

#[tokio::test]
async fn a_review_that_stops_resumes_beside_the_running_suite_or_waits_for_a_person_once_the_suite_has_answered() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut host = fake(vec![Step::ReviewStops("review: sse error: interrupted"), Step::Review(Vec::new(), Vec::new()), Step::Item("control-tests", "green"), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green")]);
    let (_, end, _, tokens) = run(&mut host, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Green), "{end:?}");
    let lines = log(&host, 0);
    assert_eq!(
        lines[2..6],
        vec![
            "answer review stops: review: sse error: interrupted".to_owned(),
            "interrupted review round 1 (Infrastructure): review ended with status \"failed\": review: sse error: interrupted".to_owned(),
            "resuming running (attempt 1 of 3): interrupted · resuming (attempt 1 of 3)".to_owned(),
            format!("start review round 2 in {TREE_APP} at commit-1 with 0 receipt(s)"),
        ],
        "an interruption of infrastructure resumes by itself, beside the suite that runs on:\n{}",
        lines.join("\n")
    );
    assert_eq!(tokens, vec!["review-1", "review-2"], "each attempt's token is kept for the close");

    let mut tracker = ReviewTracker::default();
    let mut host = fake(vec![Step::ReviewStalls, Step::Item("control-tests", "green"), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Review(Vec::new(), Vec::new())]);
    host.rulings = [true].into();
    let (_, end, _, _) = run(&mut host, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Green), "{end:?}");
    let lines = log(&host, 0);
    assert_eq!(
        lines,
        vec![
            format!("start review round 1 in {TREE_APP} at commit-1 with 0 receipt(s)"),
            format!("start item control-tests in {TREE_APP} at commit-1"),
            "answer review stalls".to_owned(),
            "answer item control-tests green".to_owned(),
            format!("start item no-secrets in {TREE_APP} at commit-1"),
            "answer item no-secrets green".to_owned(),
            format!("start item frontmatter in {TREE_KNOW} at base-know"),
            "answer item frontmatter green".to_owned(),
            format!("wait Round: {} (cause: stall)", stall_reason(300)),
            "state running: continuing the stopped review round".to_owned(),
            format!("start review round 2 in {TREE_APP} at commit-1 with 0 receipt(s)"),
            "answer review done: 0 finding(s), 0 blocking, 0 note(s)".to_owned(),
        ],
        "a review that stopped for its own cause waits for a person only once the suite has run to its end, and a continue runs the review again on the same commit"
    );
}

#[tokio::test]
async fn on_a_bot_branch_the_whole_set_runs_again_after_the_rebase_and_a_red_there_is_reported_in_full_not_reworked() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "rebased-commit".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::Item("control-tests", "red"), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green")]);
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, false, false, Start::Measure).await;
    assert!(matches!(end, Measured::Red), "the verifications table's third row: after a stale base was moved the whole set runs again; where the landing lands red on a bot's own branch, the red is reported and nothing is reworked: {end:?}");
    assert_eq!(fake.log.iter().filter(|l| l.starts_with("start item")).count(), 3, "the whole set, to its end:\n{}", fake.log.join("\n"));
    assert_eq!((m.reds.len(), m.green.len()), (1, 2), "its receipts stand as receipts");
    assert!(fake.log.iter().all(|l| !l.starts_with("start review")), "no review is started again after a clean rebase: the earned one stands");
    assert_eq!(tracker.rework_rounds, 0);
}

#[test]
fn after_a_stale_base_was_moved_a_red_rerun_goes_back_to_a_person_with_the_reason_and_only_a_bot_s_own_branch_lands_it_red() {
    let source = include_str!("quickdev.rs");
    let lines: Vec<&str> = source.lines().collect();
    let at = lines.iter().position(|l| l.trim() == "if gate_runs_again && measured_together {").expect("the new order's whole set again after a rebase");
    let block: Vec<&str> = lines[at..].iter().map(|l| l.trim()).take_while(|l| *l != "} else if gate_runs_again {").collect();
    let rerun = block.iter().position(|l| l.starts_with("match Self::remeasured_after_rebase(")).expect("the whole set runs again on the rebased tree");
    assert!(block[rerun].ends_with("agent_round: &mut agent_round }).await? {") && !block[rerun].contains("again)"), "and a red there starts no rework by itself: the stale-base section sends a red rerun back to step 4, a person, with the reason");
    let lands = block.iter().position(|l| *l == "if red_after_rebase_lands(bot_branch_landing, &targets) {").expect("a red rerun lands only on a bot's own branch");
    assert_eq!((block[lands + 1], block[lands + 2]), ("landing_reds = reds.clone();", "} else {"), "on a bot's own branch the red is reported in full and the landing goes on, as in release 0.4.1");
    let asked: Vec<&str> = block[lands + 3..].to_vec();
    assert!(asked.contains(&"let reason = format!(\"verification red after the rebase: {}\", reds.join(\"; \"));"), "any other branch goes back to the person with the reason:\n{}", asked.join("\n"));
    assert!(asked.contains(&"let wait = red_landing_wait(ctx.patched(PATCH_RED_LANDING_CONTINUE));"), "at the wait the v12 rule opened for a red landing: continue or reject, never an approve");
    assert!(asked.contains(&"WaitEnd::Taken(d) if red_landing_next(&d, verification_rework) == RedLandingNext::OneMoreRound => {"), "a continue is one more round on the person's word, not a rework that started by itself");
    assert!(asked.contains(&"approval_done = false;") && asked.contains(&"continue 'review_and_land;"), "and the task is measured again, the suite and the review, and the person approves the tree that lands");
    assert_eq!(source.matches("red_landing_wait(ctx.patched(PATCH_RED_LANDING_CONTINUE))").count(), 2, "the rule is read once per order: an execution that began before the marker keeps its own wait");
    assert_eq!(source.matches("red_landing_next(&d, verification_rework)").count(), 2);
}

#[test]
fn land_only_runs_no_item_and_its_history_says_that_no_check_was_passed() {
    let source = include_str!("land_only.rs");
    assert!(!source.contains("Acts::verify") && !source.contains("Acts::review") && !source.contains("Acts::measured"), "the verifications table's fifth row: land-only runs no item");
    assert!(source.contains("no_checks: true,"), "and its close says so");
    let mut facts = crate::history::HistoryFacts { no_checks: true, close_state: "completed".into(), ..Default::default() };
    assert!(crate::history::render(&facts).contains("No verification was run (land-only: no checks by design)."), "its history says in words that no check was passed");
    facts.no_checks = false;
    assert!(!crate::history::render(&facts).contains("land-only"), "a task's own history never borrows the words");
}

fn row(id: i64, kind: &str, round: i64, status: &str, result: Value) -> crate::store::ActivityRow {
    crate::store::ActivityRow {
        id,
        task_id: "t".into(),
        kind: kind.into(),
        round: Some(round),
        started_at: String::new(),
        elapsed_s: Some(0.0),
        tokens: None,
        turns: None,
        status: Some(status.into()),
        result: Some(result),
        attempts: Some(1),
        reason: None,
        attempt: None,
    }
}

#[test]
fn the_measuring_s_interleaved_rows_still_read_as_rounds_with_their_answers_for_the_history() {
    let f = finding(true, "reads the developer's worktree");
    let acts = vec![
        row(1, "review", 1, "done", json!({"kind": "review", "status": "done", "findings": [f], "notes": []})),
        row(2, "verify:control-tests:app", 1, "red", json!({"verdict": "red", "item": "control-tests", "repo": "app"})),
        row(3, "agent", 2, "done", json!({"status": "done", "commit": "commit-2", "rework": true, "report": {"finding_answers": [{"title": "reads the developer's worktree", "disposition": "fixed", "reason": "the suite reads a measured tree now"}]}})),
        row(4, "verify:no-secrets:app", 1, "green", json!({"verdict": "green"})),
        row(5, "review", 2, "done", json!({"kind": "review", "status": "done", "findings": [], "notes": []})),
        row(6, "verify:control-tests:app", 2, "green", json!({"verdict": "green"})),
    ];
    let rounds = crate::review::review_rounds(&acts);
    assert_eq!(rounds.iter().map(|r| r.round).collect::<Vec<_>>(), vec![1, 2], "process step 6: each measuring is one review round in the history, whatever order the rows finished in");
    assert_eq!((rounds[0].findings[0].disposition.as_deref(), rounds[0].findings[0].answer.as_deref()), (Some("fixed"), Some("the suite reads a measured tree now")), "the rework's answer is read off the rework row that follows the review, though the two overlapped in time");
    assert_eq!((rounds[0].findings[0].status, rounds[0].findings[0].resolved_round, crate::review::review_view(&acts).blocking_now), (crate::types::FindingStatus::Resolved, Some(2), 0), "and the next measuring's clean review is what clears it");
    let histories = crate::review::finding_histories(&acts);
    assert_eq!(histories["reads the developer's worktree"].rounds, vec![1], "a rework row that started before the review finished is still a rework after it: the finding is reported once, not re-reported");

    let limit = vec![
        row(1, "agent", 1, "done", json!({})),
        row(2, "verify:control-tests:app", 1, "red", json!({"verdict": "red"})),
        row(3, "review", 1, "done", json!({"kind": "review", "status": "done", "findings": [], "notes": []})),
        row(4, "verify:no-secrets:app", 1, "green", json!({"verdict": "green"})),
        row(5, "approval", 1, "done", json!({"decision": "continue"})),
    ];
    assert_eq!(crate::activities::stopped_for_person(&limit).as_deref(), Some("verify:control-tests:app: red"), "the history still says the task stopped for a person after a red verification, though the review row came after the red receipt: the rows of one measuring are one run, read by each item's latest row");
}

#[test]
fn step_7_the_close_removes_the_measured_tree_with_the_worktree_and_the_commit_stays() {
    let close = include_str!("../activities/close.rs");
    let lines: Vec<&str> = close.lines().collect();
    let at = lines.iter().position(|l| l.trim() == "match measured::remove_measured_tree(task_dir, &t.id, &repo) {").expect("the close removes the measured tree of every repository");
    assert_eq!(lines[at - 2].trim(), "if let Some(task_dir) = run_dir.parent() {", "from the task directory the worktrees are read from");
    assert!(lines[..at].iter().any(|l| l.contains("crate::worktrees::remove(&repo_dir, &wt)")) && lines[at + 8..].iter().any(|l| l.contains("crate::worktrees::prune(repo_dir)")), "after the task's worktree and before the repository's entries are pruned");
    assert!(close.contains("\"measured tree {repo} NOT removed: {e}\""), "a tree it could not remove is said, never dropped");
    assert_eq!(
        crate::activities::measured::measured_tree_dir(std::path::Path::new("/runs/t"), "t", "app"),
        std::path::PathBuf::from("/runs/t/measured/t-app.measured"),
        "the tree is under the task directory, so the close's build-output sweep and process sweep cover it, in the directory of measured trees and not among the task's worktrees: a verification finds the user documents beside the tree it measures, and a developer's worktree is never beside a measured tree"
    );
}

#[test]
fn step_5_nothing_lands_until_both_answered_green_and_a_bot_s_own_branch_keeps_its_earned_receipts() {
    let source = include_str!("quickdev.rs");
    let lines: Vec<&str> = source.lines().collect();
    let measured_at = lines.iter().position(|l| l.trim_start().starts_with("match Self::measured_together(")).expect("the measuring stands in the loop that lands");
    let again = lines[measured_at + 1..].iter().take(8).collect::<Vec<_>>();
    let again: Vec<&str> = again.iter().map(|l| l.trim()).collect();
    assert!(again.contains(&"BesideEnd::Green(measured) => green = measured.green,"), "only a measuring where both answered green goes on: {again:#?}");
    assert!(again.contains(&"BesideEnd::Again | BesideEnd::Red(_) => {") && again[3..6].contains(&"continue 'review_and_land;"), "a red measuring goes back to the measuring, never on to the landing: {again:#?}");
    let wait_at = lines.iter().position(|l| l.trim_start().starts_with("let wait_for_approval = ")).expect("the person's gate");
    assert!(measured_at < wait_at, "the landing's first step after a green measuring is the person's wait");
    let landed = lines.iter().filter(|l| l.trim_start().starts_with("let attempt = match ctx.execute_activity(Acts::land, LandIn")).count();
    assert_eq!(landed, 2, "the landing itself is the one code for both orders: earned receipts after a clean rebase on a bot's own branch keep their standing (release 0.4.1)");
    assert!(source.contains("let stood_now = stood_after_rebase(earned_checks_stand, &targets, &rebased);"), "the earned receipts still stand");
}

#[test]
fn a_run_on_the_new_order_drives_the_measuring_together_and_a_run_that_began_before_the_marker_keeps_the_old_sequence() {
    let source = include_str!("quickdev.rs");
    let lines: Vec<&str> = source.lines().collect();
    let reads: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| l.starts_with("let ") && l.contains("= ctx.patched(PATCH_")).collect();
    assert_eq!(reads.first().copied(), Some("let measured_together = ctx.patched(PATCH_COMMAND_SEQUENCE);"), "the marker is read first, where a run takes its shape: {reads:#?}");
    assert_eq!(reads.iter().filter(|l| l.contains("PATCH_COMMAND_SEQUENCE")).count(), 1, "and nowhere else: {reads:#?}");
    assert_eq!(crate::types::PATCH_COMMAND_SEQUENCE, "quickdev-v1-command-sequence");
    let first_suite = lines.iter().position(|l| l.trim_start().starts_with("Self::run_verifications(ctx, &input, &task, &repo, &changed, &run_dir, &mut reds, &mut red_briefs, &mut green).await?;")).expect("the old order's first measuring");
    assert_eq!(lines[first_suite - 2].trim(), "if !measured_together {", "the old order, suite then review, runs only for an execution that began before the marker");
    assert_eq!(lines.iter().filter(|l| l.trim() == "} else if verification_rework || review_active {").count(), 1, "and its review and rework rounds after it");
    let guards: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| l.contains("measured_together {") && !l.contains("!measured_together")).collect();
    assert_eq!(guards, vec!["let closed = if measured_together {", "if measured_together {", "if gate_runs_again && measured_together {"], "the new order at each place the old one measured: a resolution round, the measuring itself, and the whole set again after a rebase");
    assert!(!source.contains("deprecate_patch") && !source.contains("continue_as_new"), "the marker is not deprecated and no execution is continued as new: an old execution replays its own history on the same type");
    assert_eq!(crate::types::WORKFLOW_NAME, "quickdev");
    for (file, text) in [("main.rs", include_str!("../main.rs")), ("api.rs", include_str!("../api.rs"))] {
        assert!(!text.contains("PATCH_COMMAND_SEQUENCE"), "{file}: the order is the workflow's own to take; nothing moves a run onto it");
    }
}

#[tokio::test]
async fn an_item_whose_activity_gave_no_receipt_is_started_again_on_a_row_of_its_own_and_the_retry_s_receipt_stands() {
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::Item("control-tests", "green"), Step::ItemErrors("no-secrets"), Step::Item("no-secrets", "green"), Step::Review(Vec::new(), Vec::new()), Step::Item("frontmatter", "green")]);
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Green), "the errored attempt is infrastructure, not a verdict, and the retry was green: {end:?}");
    assert_eq!(log(&fake, 0), vec![
        format!("start review round 1 in {TREE_APP} at commit-1 with 0 receipt(s)"),
        format!("start item control-tests in {TREE_APP} at commit-1"),
        "answer item control-tests green".to_owned(),
        format!("start item no-secrets in {TREE_APP} at commit-1"),
        "answer item no-secrets no receipt (Payload conversion failed: Encoding error: activity Heartbeat timeout)".to_owned(),
        format!("start item no-secrets in {TREE_APP} at commit-1"),
        "answer item no-secrets green".to_owned(),
        format!("start item frontmatter in {TREE_KNOW} at base-know"),
        "answer review done: 0 finding(s), 0 blocking, 0 note(s)".to_owned(),
        "answer item frontmatter green".to_owned(),
    ], "the item is started again before the next one, on the control plane's commit, in the tree the dead attempt let go of");
    assert!(m.reds.is_empty(), "nothing is written down as red: {m:?}");
    assert_eq!(m.green.len(), 3, "one green receipt per item: {m:?}");
    assert_eq!((tracker.rounds, tracker.rework_rounds), (1, 0), "no rework round for an attempt that died");
    {
        let mut tracker = ReviewTracker::default();
        let mut fake = self::fake(vec![Step::ItemErrors("control-tests"), Step::Item("control-tests", "red"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
        let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
        assert!(matches!(end, Measured::Reworked { .. }), "a red receipt on the retry is a red: {end:?}");
        assert_eq!(m.reds, vec!["control-tests: red".to_owned()], "{m:?}");
        assert_eq!(fake.rework_rounds, vec![2], "the rework starts for the red receipt, as it does for any red");
    }
}

#[tokio::test]
async fn an_item_that_gives_no_receipt_in_every_run_it_is_started_again_ends_the_measuring_unmeasured_and_nothing_is_red() {
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::ItemErrors("control-tests"), Step::ItemErrors("control-tests"), Step::ItemErrors("control-tests"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green")]);
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    let reason = match end {
        Measured::Unmeasured { reason } => reason,
        other => panic!("the bound reached with no receipt: {other:?}"),
    };
    assert_eq!(UNMEASURED_RUNS, 2, "the first run and two more, on rows of their own");
    assert_eq!(reason, "1 verification item(s) could not be measured (control-tests: no receipt (Payload conversion failed: Encoding error: activity Heartbeat timeout)): an activity that errored or was stopped from outside is infrastructure, not a verdict", "{reason}");
    assert_eq!(log(&fake, 0).iter().filter(|l| l.starts_with("start item control-tests")).count(), 3, "{:?}", log(&fake, 0));
    assert!(m.reds.is_empty() && m.red_briefs.is_empty(), "nothing is written down as red: {m:?}");
    assert_eq!(m.green.len(), 2, "the two items that were measured stand: {m:?}");
    assert!(fake.rework_rounds.is_empty(), "no rework round: the tree was not judged");
}

#[tokio::test]
async fn with_the_verify_again_rule_and_the_unmeasured_rule_both_on_every_start_again_counts_toward_one_bound() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::ItemLost("control-tests", "activity Heartbeat timeout"), Step::ItemLost("control-tests", "activity Heartbeat timeout"), Step::ItemLost("control-tests", "activity Heartbeat timeout"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green")]);
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Unmeasured { .. }), "the bound reached: {end:?}");
    assert_eq!(fake.log.iter().filter(|l| l.starts_with("start item control-tests")).count(), 3, "the start again that the verify-again rule gives a lost heartbeat counts toward the unmeasured bound: three runs, then a wait for a person, not four:\n{}", fake.log.join("\n"));
    assert!(m.reds.is_empty(), "nothing is written down as red: {m:?}");
    let mut tracker = ReviewTracker::default();
    let mut fake = self::fake(vec![Step::ItemLost("control-tests", "activity StartToClose timeout"), Step::ItemLost("control-tests", "activity StartToClose timeout"), Step::ItemLost("control-tests", "activity StartToClose timeout"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green")]);
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Unmeasured { .. }), "an end the verify-again rule alone leaves red is the unmeasured rule's to start again, as every end that gave no verdict is: {end:?}");
    assert_eq!(fake.log.iter().filter(|l| l.starts_with("start item control-tests")).count(), 3, "{:?}", fake.log);
    assert!(m.reds.is_empty(), "{m:?}");
}

#[tokio::test]
async fn a_receipt_whose_every_run_was_stopped_from_outside_is_unmeasured_too_and_a_not_run_here_receipt_is_not() {
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::ItemStops("no-secrets"), Step::Item("no-secrets", "green"), Step::Item("control-tests", "green"), Step::Review(Vec::new(), Vec::new()), Step::Item("frontmatter", crate::builtin::NOT_RUN)]);
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
    assert!(matches!(end, Measured::Green), "the stopped receipt decided nothing; the retry's did, and not-run-here is a receipt: {end:?}");
    assert_eq!(log(&fake, 0).iter().filter(|l| l.starts_with("start item no-secrets")).count(), 2, "{:?}", log(&fake, 0));
    assert_eq!(m.green.len(), 3, "{m:?}");
    {
        let mut fake = self::fake(vec![Step::ItemStops("no-secrets"), Step::ItemStops("no-secrets"), Step::ItemStops("no-secrets"), Step::Item("control-tests", "green"), Step::Review(Vec::new(), Vec::new()), Step::Item("frontmatter", "green")]);
        let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
        let reason = match end {
            Measured::Unmeasured { reason } => reason,
            other => panic!("stopped in every run: {other:?}"),
        };
        assert_eq!(reason, "1 verification item(s) could not be measured (no-secrets: no-secrets: stopped, not a result of the code: every run of it was stopped from outside while it ran (1), and no test result was read. Run the item again.): an activity that errored or was stopped from outside is infrastructure, not a verdict", "{reason}");
        assert!(!m.green.contains_key("verify:no-secrets:app"), "a stopped receipt is not a green one: {m:?}");
    }
}

#[tokio::test]
async fn an_execution_that_began_before_the_rule_keeps_writing_a_missing_receipt_down_as_red() {
    let mut tracker = ReviewTracker::default();
    let mut fake = fake(vec![Step::ItemErrors("control-tests"), Step::Review(Vec::new(), Vec::new()), Step::Item("no-secrets", "green"), Step::Item("frontmatter", "green"), Step::Rework(true)]);
    fake.unmeasured = false;
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut agent_round = 1;
    let (m, end, _) = run_from(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure, &mut agent_round, false).await;
    assert!(matches!(end, Measured::Reworked { .. }), "{end:?}");
    assert_eq!(m.reds, vec!["control-tests: no receipt (Payload conversion failed: Encoding error: activity Heartbeat timeout)".to_owned()], "as its recorded commands replay: {m:?}");
    assert_eq!(log(&fake, 0).iter().filter(|l| l.starts_with("start item control-tests")).count(), 1, "no run again: {:?}", log(&fake, 0));
    {
        let mut fake = self::fake(vec![Step::ItemStops("no-secrets"), Step::Item("control-tests", "green"), Step::Review(Vec::new(), Vec::new()), Step::Item("frontmatter", "green")]);
        fake.unmeasured = false;
        let (m, end, _, _) = run(&mut fake, &mut tracker, &input, &at, &changed, true, true, Start::Measure).await;
        assert!(matches!(end, Measured::Green) && m.green["verify:no-secrets:app"].get("stopped").is_some(), "the stopped receipt is recorded as it was: {m:?}");
    }
}

#[test]
fn the_verify_activity_is_started_once_per_row_so_the_workflow_owns_the_retry_of_an_attempt_that_died() {
    let policy = gate_options_for(crate::types::DEFAULT_VERIFY_TIMEOUT_S).retry_policy.expect("verify has an explicit retry policy");
    assert_eq!(policy.maximum_attempts(), 1, "a retry the server scheduled at once built beside the attempt it retried (261221-tY4A); the workflow starts the item again, bounded, and that attempt waits for the dead one's build dir");
    assert_eq!(policy.non_retryable_error_types(), Vec::<String>::new(), "every failure of the activity has no receipt: each is the workflow's to run again");
}

#[test]
fn a_verify_row_whose_every_run_was_stopped_from_outside_reads_as_not_green_so_its_wait_offers_continue() {
    use crate::activities::verify_row_is_red;
    let row = |kind: &str, status: Option<&str>, result: Value| crate::store::ActivityRow {
        id: 1,
        task_id: "t".into(),
        kind: kind.into(),
        round: Some(1),
        started_at: String::new(),
        elapsed_s: None,
        tokens: None,
        turns: None,
        status: status.map(str::to_owned),
        result: Some(result),
        attempts: None,
        reason: None,
        attempt: Some(1),
    };
    let verify = "verify:ui-events:app";
    assert!(!verify_row_is_red(&row(verify, Some("green"), json!({}))), "green is green");
    assert!(!verify_row_is_red(&row(verify, Some(crate::builtin::NOT_RUN), json!({"verdict": crate::builtin::NOT_RUN}))), "not run here is not red");
    assert!(verify_row_is_red(&row(verify, Some(crate::builtin::NOT_RUN), json!({"verdict": crate::builtin::NOT_RUN, "stopped": {"signal": 9}}))), "stopped from outside: no verdict was given");
    assert!(verify_row_is_red(&row(verify, Some("error"), json!({"error": "no receipt (Payload conversion failed: Encoding error: activity Heartbeat timeout)"}))), "no receipt");
    assert!(verify_row_is_red(&row(verify, None, json!({}))), "still running");
    assert!(!verify_row_is_red(&row("agent", Some("error"), json!({}))), "only verify rows");
}

#[test]
fn review_input_carries_re_review_continuity_only_behind_its_marker_and_after_round_one() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-1".to_owned())]);
    let mut rules = RoundRules::default();
    rules.review_continuity = true;
    let plan = Measure { input: &input, input_at: &at, changed: &changed, runs: Vec::new(), spec: SPEC.to_owned(), reviewer: &reviewer(), review_active: true, rework: true, rules, start: Start::Measure, conflict_review: None };
    let finding = crate::types::ReviewFinding { blocking: true, file: "calc.py".into(), line: 3, title: "off by one".into(), detail: "boundary drops last item".into(), spec_quote: String::new(), reproduction: String::new() };
    let note = crate::types::ReviewFinding { blocking: false, file: "calc.py".into(), line: 5, title: "nit".into(), detail: String::new(), spec_quote: String::new(), reproduction: String::new() };

    let first = review_input(&plan, 1, &[]);
    assert!(first.continuation.is_none(), "first review keeps today's input shape");

    let second = review_input(&plan, 2, &[finding.clone(), note]);
    let cont = second.continuation.expect("round 2 continues the prior review");
    assert_eq!(cont.prior_round, 1);
    assert_eq!(cont.prior_findings.len(), 1, "only blocking findings are required to be re-verified");
    assert_eq!(cont.prior_findings[0].title, "off by one");
    assert!(second.retry_note.is_none());

    let mut old_rules = rules;
    old_rules.review_continuity = false;
    let old_plan = Measure { rules: old_rules, ..plan };
    assert!(review_input(&old_plan, 2, &[finding]).continuation.is_none(), "in-flight runs without the marker keep blank-session review input");
}
#[tokio::test]
async fn a_post_conflict_review_carries_paths_and_delta_diff_and_lands_only_on_clean_review_and_green_verify() {
    let input = input(crate::types::DEFAULT_REWORK_LIMIT);
    let at = measured(&input);
    let changed = BTreeMap::from([("app".to_owned(), "commit-2".to_owned())]);
    let context = crate::types::ConflictResolutionReview {
        paths: vec!["src/lib.rs".into(), "src/main.rs".into()],
        delta_diff: "--- a/src/lib.rs\n+++ b/src/lib.rs\n+keep_both()\n".into(),
        truncated: false,
    };
    let rev = reviewer();
    let plain_plan = Measure {
        input: &input, input_at: &at, changed: &changed, runs: verification_runs(&at, &changed, &at.repos[0]),
        spec: SPEC.to_owned(), reviewer: &rev, review_active: true, rework: true,
        rules: RoundRules::default(), start: Start::Measure, conflict_review: None,
    };
    let plain_review = review_input(&plain_plan, 2, &[]);
    assert!(plain_review.conflict_resolution.is_none());

    let green_script = || vec![
        Step::Review(Vec::new(), Vec::new()),
        Step::Item("control-tests", "green"),
        Step::Item("no-secrets", "green"),
        Step::Item("frontmatter", "green"),
    ];
    let mut fake_clean = fake(green_script());
    let mut tracker = ReviewTracker::default();
    let mut m = Measuring::default();
    let mut tokens = Vec::new();
    let mut agent_round = 2;
    let clean_plan = Measure {
        input: &input, input_at: &at, changed: &changed, runs: verification_runs(&at, &changed, &at.repos[0]),
        spec: SPEC.to_owned(), reviewer: &rev, review_active: true, rework: true,
        rules: RoundRules::default(), start: Start::Measure, conflict_review: Some(context.clone()),
    };
    let focused_review = review_input(&clean_plan, 2, &[]);
    assert_eq!(focused_review.conflict_resolution, Some(context.clone()), "review input carries conflict paths and resolution delta diff");
    assert_eq!(focused_review.layout, plain_review.layout, "changed-files list and layout stay available");
    let end = measure_with(&mut fake_clean, &clean_plan, &mut m, &mut tracker, &mut tokens, &mut agent_round).await.unwrap();
    assert!(matches!(end, Measured::Green), "clean review plus green verification lands: {end:?}");
    assert_eq!(fake_clean.review_inputs.len(), 1, "review actually ran and was never skipped");
    assert_eq!(fake_clean.review_inputs[0].conflict_resolution.as_ref().unwrap().paths, vec!["src/lib.rs", "src/main.rs"]);
    assert!(fake_clean.review_inputs[0].conflict_resolution.as_ref().unwrap().delta_diff.contains("keep_both()"));

    let mut fake_red = fake(vec![
        Step::Review(vec![finding(true, "resolution dropped one side")], Vec::new()),
        Step::Item("control-tests", "green"),
        Step::Item("no-secrets", "green"),
        Step::Item("frontmatter", "green"),
        Step::Rework(true),
    ]);
    let mut tracker = ReviewTracker::default();
    let mut m = Measuring::default();
    let mut tokens = Vec::new();
    let end = measure_with(&mut fake_red, &clean_plan, &mut m, &mut tracker, &mut tokens, &mut agent_round).await.unwrap();
    assert!(!matches!(end, Measured::Green), "a blocking finding on the resolution is never auto-approved: {end:?}");
    assert!(!fake_red.review_inputs.is_empty());
}
