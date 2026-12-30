    use super::*;

    fn input() -> TaskInput {
        let repo = RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: "b".into(), worktree: "/tmp/app".into() };
        TaskInput {
            task: "t".into(), project: "p".into(), workspace: "/tmp".into(), title: "t".into(), desc: "do the thing".into(), spec_files: Vec::new(),
            repos: vec![repo], base_branches: Default::default(), merge_sources: Default::default(), merge_commits: Default::default(), verifications: Vec::new(),
            verification_tools: Default::default(), verification_timeouts: Default::default(), verification_runtimes: Default::default(),
            history: Value::Null, run_dir: "/tmp/run".into(), approve: None,
            role: "developer".into(), role_prompt: String::new(), model: "m".into(), fallback: Vec::new(), thinking: "medium".into(), permission: "workspace-write".into(),
            reviewer: None, rework_limit: crate::types::DEFAULT_REWORK_LIMIT, review_timeout: None,
            review_stall_s: crate::types::DEFAULT_REVIEW_STALL_S, review_token_budget: crate::types::DEFAULT_REVIEW_TOKEN_BUDGET,
            review_turn_budget: crate::types::DEFAULT_REVIEW_TURN_BUDGET, agent_timeout: None,
            agent_stall_s: crate::types::DEFAULT_AGENT_STALL_S, agent_token_budget: crate::types::DEFAULT_AGENT_TOKEN_BUDGET,
            agent_turn_budget: crate::types::DEFAULT_AGENT_TURN_BUDGET, review_note: None,
            reattach: None,
        }
    }

    fn agent_out(status: &str, report: Value, token: &str) -> AgentOut {
        AgentOut { status: status.into(), commit: None, report, session: String::new(), token_id: token.into(), activity_id: 0, round: 1, rework: false }
    }

    fn activity_died() -> ActivityExecutionError {
        ActivityExecutionError::Serialization(temporalio_common::data_converters::PayloadConversionError::WrongEncoding)
    }

    fn interrupted_out(token: &str) -> AgentOut {
        agent_out("failed", json!({"error": "agent: sse error: interrupted", "cause": "infrastructure"}), token)
    }

    #[derive(Default)]
    struct FakeHost {
        waits: Vec<(Wait, String)>,
        kept: Vec<String>,
        rounds: Vec<AgentIn>,
        slots: Vec<(i64, bool)>,
        states: Vec<(&'static str, String)>,
        resumings: Vec<(&'static str, String, Resuming)>,
        interruptions: Vec<(String, i64, String)>,
        counts: std::collections::VecDeque<i64>,
        answers: std::collections::VecDeque<Answer>,
        script: std::collections::VecDeque<Result<AgentOut, ActivityExecutionError>>,
        closed: Vec<String>,
        store: Option<crate::store::Store>,
        slot_queue: Option<String>,
        released: usize,
    }

    impl RoundHost for FakeHost {
        async fn await_slot(&mut self, _input: &TaskInput, round: i64, rework: bool) -> Result<(), Cancelled> {
            self.slots.push((round, rework));
            Ok(())
        }

        async fn slot_queue(&mut self, _input: &TaskInput) -> Result<Option<String>, Cancelled> {
            let queued = self.slot_queue.clone();
            self.slot_queue = None;
            Ok(queued)
        }

        async fn slot_release(&mut self, _input: &TaskInput) -> Result<(), Cancelled> {
            self.released += 1;
            Ok(())
        }

        async fn run_agent(&mut self, input: AgentIn) -> Result<AgentOut, ActivityExecutionError> {
            self.rounds.push(input);
            self.script.pop_front().expect("the test scripts each continued round")
        }

        async fn interrupted(&mut self, input: &TaskInput, kind: &str, round: i64, why: &str, cause: RoundCause) -> Result<i64, Cancelled> {
            assert_eq!(cause, RoundCause::Infrastructure, "only an infrastructure interruption is counted");
            self.interruptions.push((kind.to_owned(), round, why.to_owned()));
            match (&self.store, self.counts.pop_front()) {
                (Some(store), _) => Ok(store.mark_round_interrupted(&input.task, kind, round, why, cause.as_str(), INTERRUPT_LIMIT, true, "workflow").unwrap().0),
                (None, Some(count)) => Ok(count),
                (None, None) => Ok(self.interruptions.len() as i64),
            }
        }

        async fn wait_ruling(&mut self, _input: &TaskInput, reason: String, _token_ids: Vec<String>, wait: Wait) -> Result<WaitEnd, Cancelled> {
            self.waits.push((wait, reason));
            Ok(match self.answers.pop_front().expect("the test scripts each wait") {
                Answer::Taken(d) => WaitEnd::Taken(Decision { decision: d.into(), reason: None, actor: None }),
                Answer::Closed => WaitEnd::Closed(RunResult { close_state: "canceled".into(), reason: Some("rejected by the person".into()), landed: Vec::new(), history_error: None }),
            })
        }

        async fn preserve_wip(&mut self, _input: &TaskInput, why: &str) -> Result<(), Cancelled> {
            self.kept.push(format!("activity: {why}"));
            Ok(())
        }

        async fn preserve_report(&mut self, _input: &TaskInput, status: &str, _summary: &str, _report: &Value, _agent_activity: Option<i64>) -> Result<(), Cancelled> {
            self.kept.push(format!("report: {status}"));
            Ok(())
        }

        async fn close_canceled(&mut self, _input: &TaskInput, reason: String, _token_ids: Vec<String>) -> Result<RunResult, Cancelled> {
            self.closed.push(reason.clone());
            Ok(RunResult { close_state: "canceled".into(), reason: Some(reason), landed: Vec::new(), history_error: None })
        }

        fn set_state(&mut self, state: &'static str, detail: &str) {
            self.states.push((state, detail.to_owned()));
        }

        fn set_resuming(&mut self, state: &'static str, detail: &str, resuming: Resuming) {
            self.resumings.push((state, detail.to_owned(), resuming));
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Answer {
        Taken(&'static str),
        Closed,
    }

    fn taken(d: &'static str) -> Answer {
        Answer::Taken(d)
    }

    fn rejected() -> Answer {
        Answer::Closed
    }


    #[tokio::test]
    async fn a_stalled_round_waits_for_continue_and_the_next_round_resumes_the_kept_worktree() {
        let input = input();
        let repo = input.repos[0].clone();
        let stall = agent_out("failed", json!({"wait_reason": crate::types::stall_reason(300)}), "tok-1");
        let mut host = FakeHost {
            answers: [taken("continue")].into(),
            script: [Ok(agent_out("done", json!({"summary": "went on from where it stopped"}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];

        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(stall), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("a continue must resume the round") };
        assert_eq!(out.status, "done");
        assert_eq!(round, 2, "the continuation's round number comes back to the caller");
        assert_eq!(host.waits, vec![(Wait::from(WaitKind::Round), "stalled for 300 s: no model call or tool result (cause: stall)".to_owned())], "the wait is a stopped round's, on the stall's own reason with its class");
        assert_eq!(host.kept, vec!["report: failed".to_owned()], "the stalled round's uncommitted work is kept before the wait");
        assert_eq!(host.rounds.len(), 1, "a continue runs the next round");
        let run = &host.rounds[0];
        assert!(run.resume, "the continued round keeps the worktree and transcript");
        assert!(!run.rework, "the first round's continuation is not a rework");
        assert_eq!(run.round, 2, "the continuation is a new round");
        assert_eq!(run.spec, "do the thing\n\ncontinue", "the same spec plus continue");
        assert_eq!(tokens, vec!["tok-1".to_owned(), "tok-2".to_owned()], "both rounds' tokens go to the history");
        assert_eq!(host.states, vec![("running", "continuing the stopped round (round 2)".to_owned())]);
        assert!(host.closed.is_empty(), "nothing closed");
        assert!(host.interruptions.is_empty() && host.resumings.is_empty(), "a stall asks a person; it is not an interruption");
    }

    #[tokio::test]
    async fn every_continued_round_asks_for_a_slot_before_it_runs() {
        let input = input();
        let repo = input.repos[0].clone();
        let stall = agent_out("failed", json!({"wait_reason": crate::types::stall_reason(300)}), "tok-1");
        let mut host = FakeHost {
            answers: [taken("continue")].into(),
            script: [Ok(agent_out("done", json!({"summary": "went on"}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];
        let _ = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(stall), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
        assert_eq!(host.slots, vec![(2, false)], "the continued round waits for a slot before it starts");
        assert_eq!(host.rounds.len(), 1, "the same round then runs");
    }

    #[tokio::test]
    async fn rejecting_a_stopped_round_closes_and_a_round_past_its_cost_threshold_keeps_going() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost { answers: [rejected()].into(), ..Default::default() };
        let mut tokens = vec!["tok-1".to_owned()];
        let closed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(agent_out("failed", json!({"wait_reason": "stopped by a person"}), "tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
        assert!(matches!(closed, RoundEnd::Closed(_)), "a reject stops instead of continuing");
        assert!(host.rounds.is_empty(), "no round runs after a reject");

        let mut host = FakeHost::default();
        let mut tokens = vec!["tok-1".to_owned()];
        let ran_on = agent_out("done", json!({"summary": "ran past the notice threshold", "notice": "this round used 52.1M tokens and 214 turns; it passed the notice threshold (50.0M tokens, 300 turns): counted, not stopped"}), "tok-1");
        let end = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(ran_on), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
        let RoundEnd::Agent { out, round } = end else { panic!("a round that ran on goes back to its caller") };
        assert_eq!((out.status.as_str(), round), ("done", 1), "the round's own status and number come back");
        assert!(host.waits.is_empty(), "a round past its cost threshold asks nobody");
        assert!(host.kept.is_empty(), "its work is its own report's, not kept aside");
        assert!(host.rounds.is_empty() && host.interruptions.is_empty() && host.resumings.is_empty(), "no round ran, nothing was counted or resumed");
        assert_eq!(tokens, vec!["tok-1".to_owned()], "no token of a round that never ran joins the history");
    }

    #[tokio::test]
    async fn a_failed_activity_and_a_stopped_continuation_each_wait_again() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost {
            answers: [taken("continue"), taken("continue")].into(),
            script: [Ok(agent_out("failed", json!({"wait_reason": crate::types::stall_reason(300)}), "tok-2")), Ok(agent_out("done", json!({}), "tok-3"))].into(),
            ..Default::default()
        };
        let mut tokens = Vec::new();

        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::NoReport { why: "run_agent failed: worktree /tmp/app is dirty before the run".into(), cause: RoundCause::Agent }, "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("a continue must run the round again") };
        assert_eq!(out.status, "done");
        assert_eq!(round, 3, "the retry is round 2, the round after its stall is round 3");
        assert_eq!(
            host.waits,
            vec![
                (Wait::from(WaitKind::Round), "run_agent failed: worktree /tmp/app is dirty before the run (cause: agent)".to_owned()),
                (Wait::from(WaitKind::Round), "stalled for 300 s: no model call or tool result (cause: stall)".to_owned()),
            ],
            "the failed activity waits on its own reason, the stalled retry on the stall's"
        );
        assert_eq!(host.kept, vec!["activity: run_agent failed: worktree /tmp/app is dirty before the run".to_owned(), "report: failed".to_owned()]);
        assert_eq!(host.rounds.iter().map(|r| (r.round, r.resume)).collect::<Vec<_>>(), vec![(2, true), (3, true)], "both rounds resume the kept worktree");
        assert_eq!(tokens, vec!["tok-2", "tok-3"], "the tokens of the rounds that reported");
        assert!(host.interruptions.is_empty() && host.resumings.is_empty(), "a failure of the round's own is not an interruption");
        assert!(host.closed.is_empty(), "an approve no longer closes a failed round: nothing closed");
    }

    #[tokio::test]
    async fn a_blocked_report_waits_for_continue_with_its_questions_under_the_reason() {
        let input = input();
        let repo = input.repos[0].clone();
        let report = json!({"summary": "Needs a decision.", "open_questions": ["Truncate or wrap?"]});
        let mut host = FakeHost { answers: [rejected()].into(), ..Default::default() };
        let mut tokens = vec!["tok-1".to_owned()];
        let closed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(agent_out("blocked", report, "tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
        assert!(matches!(closed, RoundEnd::Closed(_)));
        assert_eq!(host.waits, vec![(Wait::from(WaitKind::Round), "run_agent ended with status \"blocked\": Needs a decision. (cause: agent)\nOpen questions:\n- Truncate or wrap?".to_owned())]);
        assert_eq!(host.kept, vec!["report: blocked".to_owned()], "a blocked round's uncommitted work is kept before the wait");
    }

    #[tokio::test]
    async fn a_done_round_is_handed_back_without_a_wait() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost::default();
        let mut tokens = Vec::new();
        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(agent_out("done", json!({}), "tok-1")), "do the thing", 4, true, &mut tokens, false, true, false).await.unwrap();
        assert!(matches!(resumed, RoundEnd::Agent { round: 4, .. }));
        assert!(host.waits.is_empty() && host.kept.is_empty() && host.rounds.is_empty());
    }

    const QUOTA_429: &str = r#"agent: http error 429: {"error":{"code":"1308","message":"Usage limit reached for 5 hour. Your limit will reset at 2026-12-04 06:26:18"}}"#;


    #[tokio::test]
    async fn a_continue_at_an_older_executions_stopped_round_runs_the_next_round_from_the_kept_worktree() {
        let input = input();
        let repo = input.repos[0].clone();
        let quota = agent_out("failed", json!({"error": QUOTA_429}), "tok-1");
        let mut host = FakeHost {
            answers: [taken("continue")].into(),
            script: [Ok(agent_out("done", json!({"summary": "went on after the provider's limit"}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];

        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(quota.clone()), "do the thing", 1, false, &mut tokens, true, false, false).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("a continue must resume the round") };
        assert_eq!(out.status, "done");
        assert_eq!(round, 2, "the continuation's round number comes back to the caller");
        assert_eq!(
            host.waits,
            vec![(Wait::older(WaitKind::Approval), format!("run_agent ended with status \"failed\" (infrastructure: the model provider's usage limit, which resets at 2026-12-04 06:26:18): {QUOTA_429} (cause: infrastructure)"))],
            "the older wait, on the round's own reason, which says what stopped it and when it resets"
        );
        assert_eq!(host.kept, vec!["report: failed".to_owned()], "the stopped round's uncommitted work is kept before the wait");
        assert_eq!(host.rounds.len(), 1, "the continue runs the next round");
        assert!(host.rounds[0].resume, "it is the resuming kind: the runtime keeps HEAD and the uncommitted work");
        assert_eq!((host.rounds[0].round, host.rounds[0].rework), (2, false), "a new round, not a rework");
        assert_eq!(host.rounds[0].spec, "do the thing\n\ncontinue", "the same spec plus continue");
        assert_eq!(host.rounds[0].repo.worktree, "/tmp/app", "in the same worktree");
        assert_eq!(tokens, vec!["tok-1", "tok-2"], "both rounds' tokens go to the history");
        assert_eq!(host.states, vec![("running", "continuing the stopped round (round 2)".to_owned())]);
        assert!(host.closed.is_empty(), "nothing closed");
        assert!(host.interruptions.is_empty() && host.resumings.is_empty(), "an older execution never resumes by itself: its first interruption waits, as it always did");

        let mut host = FakeHost { answers: [taken("approve")].into(), ..Default::default() };
        let mut tokens = vec!["tok-1".to_owned()];
        let back = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(quota.clone()), "do the thing", 1, false, &mut tokens, true, false, false).await.unwrap();
        assert!(matches!(&back, RoundEnd::Agent { out, round: 1 } if out.status == "failed" && out.token_id == "tok-1"), "the approve hands the stopped report back as it stopped: {back:?}");
        assert!(host.rounds.is_empty() && host.closed.is_empty(), "nothing continues and nothing closes on an approve: the caller's older rule decides");
        assert!(host.states.is_empty(), "the loop sets no state of its own after an approve: the wait's own (agent report approved; continuing) stands, as it always did");
        assert_eq!(host.kept, vec!["report: failed".to_owned()], "the work is kept before that wait too");
        assert_eq!(tokens, vec!["tok-1"], "no round ran, so no token joined");

        let mut host = FakeHost { answers: [rejected()].into(), ..Default::default() };
        let closed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(quota), "do the thing", 1, false, &mut Vec::new(), true, false, false).await.unwrap();
        assert!(matches!(closed, RoundEnd::Closed(_)), "a reject ends the older wait too: {closed:?}");
    }

    #[tokio::test]
    async fn an_older_executions_failed_activity_continues_too_and_its_approve_reports_no_round_to_go_on_with() {
        let input = input();
        let repo = input.repos[0].clone();
        let why = "run_agent timed out (the worker died or lost its heartbeat while the agent ran); no automatic retry".to_owned();
        assert_eq!(older_agent_activity_failure("run_agent", &activity_failure("Activity task timed out")), (why.clone(), RoundCause::Infrastructure));

        let mut host = FakeHost { answers: [taken("continue")].into(), script: [Ok(agent_out("done", json!({}), "tok-2"))].into(), ..Default::default() };
        let mut tokens = Vec::new();
        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::NoReport { why: why.clone(), cause: RoundCause::Infrastructure }, "do the thing", 1, false, &mut tokens, true, false, false).await.unwrap();
        assert!(matches!(resumed, RoundEnd::Agent { round: 2, .. }), "the continue runs the round again: {resumed:?}");
        assert_eq!(host.waits, vec![(Wait::older(WaitKind::Approval), format!("{why} (cause: infrastructure)"))], "the older wait, on the failure's own reason, with its class");
        assert_eq!(host.kept, vec![format!("activity: {why}")], "the failed activity's work is kept before the wait");
        assert!(host.rounds[0].resume && host.rounds[0].round == 2, "again from the kept worktree, under the next number");
        assert_eq!(tokens, vec!["tok-2"], "the tokens of the round that reported");

        let mut host = FakeHost { answers: [taken("approve")].into(), ..Default::default() };
        let back = continue_round_with(&mut host, &input, &repo, StoppedRound::NoReport { why: why.clone(), cause: RoundCause::Infrastructure }, "do the thing", 1, false, &mut Vec::new(), true, false, false).await.unwrap();
        assert!(matches!(&back, RoundEnd::Unreported { why: w } if *w == why), "the approve reports that there is no report to go on with: {back:?}");
        assert!(host.rounds.is_empty() && host.closed.is_empty(), "the loop closes nothing itself: the caller's older rule says what that approve means for its step");
    }


    #[tokio::test]
    async fn an_infrastructure_interruption_resumes_the_round_by_itself_from_the_kept_worktree() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost {
            script: [Ok(agent_out("done", json!({"summary": "continued from the worktree"}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];

        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(interrupted_out("tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("the retry's result comes back to the caller") };
        assert_eq!(out.status, "done");
        assert_eq!(round, 2, "the retry ran as round 2; a later rework counts from it");
        assert!(host.waits.is_empty(), "an infrastructure interruption asks nobody: {:?}", host.waits);
        assert_eq!(host.interruptions, vec![("agent".to_owned(), 1, "agent: sse error: interrupted".to_owned())], "the interrupted round is counted once, with the round's own words");
        assert!(host.kept.is_empty(), "nothing waits, so nothing is kept on the side: the worktree is the kept work the retry starts from");
        assert_eq!(host.rounds.len(), 1, "the retry (the caller ran the first round)");
        let retry = &host.rounds[0];
        assert!(retry.resume, "the retry keeps the worktree and the uncommitted work of the round it continues");
        assert_eq!(retry.round, 2);
        assert!(!retry.rework, "a retried first round stays a first round");
        assert_eq!(retry.spec, format!("do the thing{}", interrupted_note(1, "agent: sse error: interrupted")), "the spec is the task's, plus the note about the round before: {}", retry.spec);
        assert_eq!(tokens, vec!["tok-1".to_owned(), "tok-2".to_owned()], "both rounds' tokens go to the history");
        assert_eq!(host.resumings, vec![("running", "interrupted · resuming (attempt 2 of 3)".to_owned(), Resuming { attempt: 2, limit: 3 })], "the task view says it in words, and as a field");
        assert!(host.states.is_empty() && host.closed.is_empty(), "a resume by itself is not a continuation and closes nothing");
    }

    #[tokio::test]
    async fn an_activity_that_died_with_the_worker_is_an_interruption_too() {
        let input = input();
        let repo = input.repos[0].clone();
        for message in ["Activity task timed out", "Activity task failed: error sending request for url (http://127.0.0.1:8793/v1/chat/completions): connection reset by peer"] {
            let (why, cause) = agent_activity_failure(&activity_failure(message), false, 1);
            assert_eq!(cause, RoundCause::Infrastructure, "{message}");
            let mut host = FakeHost {
                script: [Ok(agent_out("done", json!({}), "tok-2"))].into(),
                ..Default::default()
            };
            let mut tokens = Vec::new();
            let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::NoReport { why: why.clone(), cause }, "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
            let RoundEnd::Agent { out, round } = resumed else { panic!("the retry's result comes back") };
            assert_eq!((out.status.as_str(), round), ("done", 2));
            assert!(host.waits.is_empty() && host.kept.is_empty(), "nobody is asked and nothing waits: {:?} {:?}", host.waits, host.kept);
            assert_eq!(host.interruptions.len(), 1);
            assert!(host.interruptions[0].2.starts_with("run_agent ") && (why.contains("timed out") || why.contains("connection reset by peer")), "the activity's own words: {}", host.interruptions[0].2);
            assert_eq!(host.resumings[0].1, "interrupted · resuming (attempt 2 of 3)");
            assert_eq!(tokens, vec!["tok-2".to_owned()], "the failed activity returned no token");
            assert!(host.rounds[0].resume && host.rounds[0].round == 2);
        }
    }

    #[tokio::test]
    async fn the_counter_stops_at_three_and_the_task_waits_for_continue() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost {
            answers: [taken("continue")].into(),
            script: [Ok(interrupted_out("tok-2")), Ok(interrupted_out("tok-3")), Ok(agent_out("done", json!({}), "tok-4"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];

        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(interrupted_out("tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("a continue resumes the round") };
        assert_eq!(out.status, "done");
        assert_eq!(round, 4, "the continued retry is round 4");
        assert_eq!(host.interruptions.len(), 3, "three interruptions are counted, and the counter stops there");
        assert_eq!(host.interruptions.iter().map(|(_, r, ..)| *r).collect::<Vec<_>>(), vec![1, 2, 3], "each interrupted round is counted once");
        assert_eq!(
            host.waits,
            vec![(Wait::from(WaitKind::Round), "interrupted three times: agent: sse error: interrupted; continue to resume the round from its kept work, reject to stop (cause: infrastructure)".to_owned())],
            "the third interruption waits, with the reason the ticket names and its class"
        );
        assert_eq!(host.kept, vec!["report: failed".to_owned()], "before the wait the third round's work is kept on the side, as before any wait");
        assert_eq!(host.resumings.iter().map(|(_, detail, _)| detail.clone()).collect::<Vec<_>>(), vec!["interrupted · resuming (attempt 2 of 3)".to_owned(), "interrupted · resuming (attempt 3 of 3)".to_owned()], "the first two retries resume by themselves");
        assert_eq!(host.states, vec![("running", "resuming round 3 after its interruption (continued)".to_owned())], "the third needed the person's continue");
        assert_eq!(host.rounds.len(), 3, "two retries, and the continued one");
        assert!(host.rounds[2].resume && host.rounds[2].round == 4);
        assert_eq!(host.rounds[2].spec, format!("do the thing{}", interrupted_note(3, "agent: sse error: interrupted")), "the continued round is told which round was interrupted");
        assert_eq!(tokens.len(), 4, "every round's token is kept for the history");

        let mut host = FakeHost {
            script: [Ok(interrupted_out("tok-1")), Ok(interrupted_out("tok-2"))].into(),
            answers: [rejected()].into(),
            ..Default::default()
        };
        let mut tokens = Vec::new();
        let closed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(interrupted_out("tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
        assert!(matches!(closed, RoundEnd::Closed(_)), "a reject closes the task");
        assert_eq!(host.rounds.len(), 2, "no round runs after a reject");
        assert_eq!(host.interruptions.len(), 3);
    }

    #[tokio::test]
    async fn an_interrupted_rework_resumes_as_that_rework() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost {
            script: [Ok(agent_out("done", json!({}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = Vec::new();

        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(interrupted_out("tok-1")), "the spec plus the findings", 3, true, &mut tokens, false, true, false).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("the retry's result comes back") };
        assert_eq!(out.status, "done");
        assert_eq!(round, 4);
        assert!(host.waits.is_empty());
        assert_eq!(host.interruptions[0], ("agent".to_owned(), 3, "agent: sse error: interrupted".to_owned()), "the interrupted round is rework round 3");
        assert!(host.rounds[0].rework && host.rounds[0].resume && host.rounds[0].round == 4);
        assert!(host.rounds[0].spec.starts_with("the spec plus the findings"), "the rework brief stays: {}", host.rounds[0].spec);
        assert_eq!(host.resumings, vec![("rework", "interrupted · resuming (attempt 2 of 3)".to_owned(), Resuming { attempt: 2, limit: 3 })], "a retried rework is still the rework state");
    }

    #[tokio::test]
    async fn an_agents_own_failure_waits_for_a_person_as_before_and_is_never_counted() {
        let input = input();
        let repo = input.repos[0].clone();
        let failed = agent_out("failed", json!({"summary": "The agent ended without a valid final_report.", "cause": "agent"}), "tok-1");
        let mut host = FakeHost {
            answers: [taken("continue")].into(),
            script: [Ok(agent_out("done", json!({}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = Vec::new();
        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(failed), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
        let RoundEnd::Agent { out, round } = resumed else { panic!("the round's own end waits for a person: {resumed:?}") };
        assert_eq!((out.status.as_str(), round), ("done", 2));
        assert_eq!(host.waits, vec![(Wait::from(WaitKind::Round), "run_agent ended with status \"failed\": The agent ended without a valid final_report. (cause: agent)".to_owned())]);
        assert_eq!(host.kept, vec!["report: failed".to_owned()], "its uncommitted work is kept before the wait");
        assert!(host.interruptions.is_empty() && host.resumings.is_empty(), "an agent's own failure is not an interruption");
        assert!(host.rounds[0].resume && host.rounds[0].spec == "do the thing\n\ncontinue", "a continue runs the next round from the kept worktree with the same spec plus continue");

        for (status, report, words) in [
            ("blocked", json!({"summary": "need a decision", "cause": "agent"}), "run_agent ended with status \"blocked\": need a decision (cause: agent)".to_owned()),
            ("failed", json!({"wait_reason": "stalled for 300 s: no model call or tool result", "cause": "stall"}), "stalled for 300 s: no model call or tool result (cause: stall)".to_owned()),
            ("failed", json!({"wait_reason": "stopped by a person", "cause": "agent"}), "stopped by a person (cause: agent)".to_owned()),
        ] {
            let mut host = FakeHost { answers: [rejected()].into(), ..Default::default() };
            let closed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(agent_out(status, report, "tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
            assert!(matches!(closed, RoundEnd::Closed(_)));
            assert_eq!(host.waits, vec![(Wait::from(WaitKind::Round), words)]);
            assert!(host.rounds.is_empty() && host.interruptions.is_empty() && host.resumings.is_empty(), "the round's own stop: counted and resumed never");
        }

        let (why, cause) = agent_activity_failure(&activity_failure("worktree /tmp/app is dirty before the run"), true, 3);
        assert_eq!(cause, RoundCause::Agent);
        assert!(why.starts_with("the rework agent failed (round 3): ") && why.ends_with("worktree /tmp/app is dirty before the run"), "the rework's own words: {why}");
    }

    #[tokio::test]
    async fn a_round_past_its_cost_threshold_after_an_interruption_asks_nobody() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost {
            script: [
                Ok(agent_out("done", json!({"summary": "ran past the notice threshold"}), "tok-2")),
            ]
            .into(),
            ..Default::default()
        };
        let mut tokens = Vec::new();

        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(interrupted_out("tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("the round ends done") };
        assert_eq!((out.status.as_str(), round), ("done", 2), "the continued round ran to its own end");
        assert!(host.waits.is_empty(), "neither the interruption nor the round's cost asked a person");
        assert_eq!(host.interruptions.iter().map(|(_, r, ..)| *r).collect::<Vec<_>>(), vec![1], "round 1 was interrupted; nothing else was counted");
        let specs: Vec<&String> = host.rounds.iter().map(|r| &r.spec).collect();
        assert_eq!(specs[0], &format!("do the thing{}", interrupted_note(1, "agent: sse error: interrupted")), "the resumed round is told which round was interrupted");
        assert!(host.rounds.iter().all(|r| r.resume == (r.round > 1)));

        let mut host = FakeHost {
            script: [Ok(interrupted_out("tok-2")), Ok(agent_out("done", json!({}), "tok-3"))].into(),
            ..Default::default()
        };
        let mut tokens = Vec::new();
        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(interrupted_out("tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
        let RoundEnd::Agent { out, round } = resumed else { panic!("the round ends done") };
        assert_eq!((out.status.as_str(), round), ("done", 3));
        assert!(host.waits.is_empty(), "two interruptions and a cost stop later, nobody was asked");
        assert_eq!(host.interruptions.iter().map(|(_, r, ..)| *r).collect::<Vec<_>>(), vec![1, 2], "each interrupted round is counted once");
    }

    #[tokio::test]
    async fn an_execution_that_began_before_the_marker_waits_at_its_first_interruption() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost {
            answers: [taken("continue")].into(),
            script: [Ok(agent_out("done", json!({}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = Vec::new();
        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(interrupted_out("tok-1")), "do the thing", 1, false, &mut tokens, false, false, false).await.unwrap();
        let RoundEnd::Agent { round, .. } = resumed else { panic!("a continue resumes the round") };
        assert_eq!(round, 2);
        assert_eq!(host.waits, vec![(Wait::from(WaitKind::Round), "run_agent ended with status \"failed\": agent: sse error: interrupted (cause: infrastructure)".to_owned())], "the old wait, with the class on its line");
        assert!(host.interruptions.is_empty() && host.resumings.is_empty(), "nothing is counted or resumed by itself before the marker");
        assert_eq!(host.rounds[0].spec, "do the thing\n\ncontinue", "the continuation is the ordinary one");
    }

    #[tokio::test]
    async fn a_round_running_at_shutdown_resumes_at_start_without_an_approval() {
        use crate::events::EventLog;
        use crate::store::{Store, TaskRow};
        let d = crate::test_dir("workflow-resume-at-start");
        let store = Store::open(&d.join("home")).unwrap();
        store.upsert_project("p", "/tmp").unwrap();
        store
            .insert_task(&TaskRow {
                id: "t".into(), project: "p".into(), created_by: "host".into(), owner: None, created_at: crate::store::now(),
                tags: json!([]), title: "t".into(), desc: "do the thing".into(), spec_files: json!([]), model_overrides: json!({}),
                workflow: "quickdev".into(), workflow_id: Some("wf".into()), worktrees: json!([]), rounds: 0, close_state: None,
                modified_at: crate::store::now(), interrupts: 0, bases: serde_json::json!({}),
            })
            .unwrap();
        let act = store.start_activity("t", "agent", Some(1)).unwrap();
        store.set_activity_tokens(act, &json!({"token_id": "tok-1", "token_ids": ["tok-1", "tok-1-renewed"]}), None).unwrap();
        assert_eq!(store.activity(act).unwrap().unwrap().status, None);

        #[derive(Clone, Default)]
        struct Revoked(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
        async fn revoke(axum::extract::State(st): axum::extract::State<Revoked>, axum::extract::Path(id): axum::extract::Path<String>) -> &'static str {
            st.0.lock().unwrap().push(id);
            "revoked"
        }
        let revoked = Revoked::default();
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let admin = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().route("/admin/tokens/{id}", axum::routing::delete(revoke)).with_state(revoked.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let ctx = crate::activities::Ctx { store: store.clone(), events: EventLog::new(), gateway: crate::gateway::Gateway::new(&admin), gateway_proxy: String::new(), data_dir: d.join("home") };

        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        let started_at = crate::store::now();
        let ended = crate::activities::reconcile_interrupted_rounds(&ctx, &started_at).await.unwrap();
        assert_eq!(ended.iter().map(|(id, task, token)| (*id, task.as_str(), token.as_deref())).collect::<Vec<_>>(), vec![(act, "t", Some("tok-1"))]);
        assert_eq!(revoked.0.lock().unwrap().as_slice(), ["tok-1", "tok-1-renewed"], "nothing else would revoke the dead round's tokens, the renewed one included, before their TTL");
        assert_eq!(reconcile_calls(&ctx, &started_at).await, 0, "a second start finds nothing left open");
        let row = store.activity(act).unwrap().unwrap();
        assert_eq!(row.status.as_deref(), Some("error"), "the step no longer reads as running");
        let reason = row.reason.clone().unwrap();
        assert!(reason.contains("serve process changed") && reason.ends_with("(cause: infrastructure)"), "{reason}");
        assert_eq!(row.result.as_ref().unwrap()["interrupted"], json!(true));
        assert_eq!(store.task("t").unwrap().unwrap().interrupts, 0, "counted by the workflow, never here");
        let events = ctx.events.after(0);
        assert!(events.iter().any(|e| e.task == "t" && e.change["interrupted"] == json!(true) && e.change["by"] == "serve start"), "{events:?}");

        let input = input();
        let repo = input.repos[0].clone();
        let (why, cause) = agent_activity_failure(&activity_failure("Activity task timed out"), false, 1);
        let mut host = FakeHost {
            script: [Ok(agent_out("done", json!({}), "tok-2"))].into(),
            store: Some(store.clone()),
            ..Default::default()
        };
        let mut tokens = Vec::new();
        let out = continue_round_with(&mut host, &input, &repo, StoppedRound::NoReport { why, cause }, "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
        let RoundEnd::Agent { out, round } = out else { panic!("the round resumes: {out:?}") };
        assert_eq!((out.status.as_str(), round), ("done", 2));
        assert!(host.waits.is_empty() && host.kept.is_empty(), "resumes without an approval: {:?} {:?}", host.waits, host.kept);
        assert_eq!(host.resumings[0].1, "interrupted · resuming (attempt 2 of 3)");
        assert!(host.rounds[0].resume && host.rounds[0].round == 2);
        assert_eq!(store.task("t").unwrap().unwrap().interrupts, 1, "counted once, by the workflow");
        let row = store.activity(act).unwrap().unwrap();
        assert!(row.reason.as_deref().unwrap().starts_with("interrupted: the control plane restarted while the round ran"), "the serve start's words stay on the row; the workflow's recording counts it: {:?}", row.reason);
        assert_eq!(row.result.as_ref().unwrap()["counted"], json!(true));
        assert_eq!(row.result.as_ref().unwrap()["interrupted_by"], json!("serve start"));
        let note = &host.rounds[0].spec;
        assert!(note.contains("round 1) was interrupted before it finished — run_agent timed out (the worker died or lost its heartbeat while the agent ran) —"), "{note}");
        let _ = std::fs::remove_dir_all(d);
    }

    async fn reconcile_calls(ctx: &crate::activities::Ctx, since: &str) -> usize {
        crate::activities::reconcile_interrupted_rounds(ctx, since).await.unwrap().len()
    }

    #[tokio::test]
    async fn an_interrupted_review_resumes_by_itself_and_at_three_waits_for_continue() {
        let input = input();
        let mut tokens = Vec::new();
        let interrupted = |why: &str| (format!("review ended with status \"failed\": {why}"), RoundCause::Infrastructure);

        let mut host = FakeHost::default();
        let again = review_stopped_with(&mut host, &input, 1, interrupted("review: sse error: interrupted").0, RoundCause::Infrastructure, &mut tokens, true, false).await.unwrap();
        assert_eq!(again, ReviewStop::Again(Some(Resuming { attempt: 2, limit: 3 })));
        assert_eq!(host.interruptions, vec![("review".to_owned(), 1, "review ended with status \"failed\": review: sse error: interrupted".to_owned())]);
        assert!(host.waits.is_empty() && host.kept.is_empty(), "nobody is asked under the allowance");
        assert_eq!(host.resumings, vec![("running", "interrupted · resuming (attempt 2 of 3)".to_owned(), Resuming { attempt: 2, limit: 3 })]);

        let mut host = FakeHost { answers: [rejected()].into(), counts: [3].into(), ..Default::default() };
        let closed = review_stopped_with(&mut host, &input, 3, "review ended with status \"failed\": review activity failed: Activity task timed out".to_owned(), RoundCause::Infrastructure, &mut tokens, true, false).await.unwrap();
        assert!(matches!(closed, ReviewStop::Closed(_)), "a reject closes the task");
        assert_eq!(host.waits, vec![(Wait::from(WaitKind::Round), "interrupted three times: review ended with status \"failed\": review activity failed: Activity task timed out; continue to resume the round from its kept work, reject to stop (cause: infrastructure)".to_owned())]);
        let mut host = FakeHost { answers: [taken("continue")].into(), counts: [3].into(), ..Default::default() };
        let again = review_stopped_with(&mut host, &input, 3, "review ended with status \"failed\": review: sse error: interrupted".to_owned(), RoundCause::Infrastructure, &mut tokens, true, false).await.unwrap();
        assert_eq!(again, ReviewStop::Again(None), "a continue runs the review once more");
        assert_eq!(host.states, vec![("running", "continuing the interrupted review round".to_owned())]);
        assert!(host.resumings.is_empty(), "the continued review is not an automatic resume");

        for (reason, cause, said) in [
            ("stalled for 300 s: no model call or tool result".to_owned(), RoundCause::Stall, "stalled for 300 s: no model call or tool result (cause: stall)".to_owned()),
            ("review budget reached (1 tokens, 1 turns); it was still working; a person must decide".to_owned(), RoundCause::Budget, "review budget reached (1 tokens, 1 turns); it was still working; a person must decide (cause: budget)".to_owned()),
            ("review ended with status \"failed\": looked at it".to_owned(), RoundCause::Agent, "review ended with status \"failed\": looked at it (cause: agent)".to_owned()),
        ] {
            let mut host = FakeHost { answers: [taken("continue")].into(), ..Default::default() };
            let again = review_stopped_with(&mut host, &input, 2, reason, cause, &mut tokens, true, false).await.unwrap();
            assert_eq!(again, ReviewStop::Again(None), "{said}");
            assert_eq!(host.waits, vec![(Wait::from(WaitKind::Round), said.clone())], "{said}");
            assert!(host.interruptions.is_empty() && host.resumings.is_empty(), "the review's own stop is never counted: {said}");
        }
        let mut host = FakeHost { slot_queue: Some("queued since 22:42: 1 running, at most 1 · 1st in line".to_owned()), ..Default::default() };
        let again = review_stopped_with(&mut host, &input, 2, "review ended with status \"failed\": stopped by a person".to_owned(), RoundCause::Agent, &mut tokens, true, true).await.unwrap();
        assert_eq!(again, ReviewStop::Again(None), "the review runs again once its ticket has the slot");
        assert!(host.waits.is_empty(), "a hand-over's stop is not a person's to continue");
        assert_eq!(host.slots, vec![(2, false)], "it asks for its slot before the review runs again");
        assert_eq!(host.states, vec![("running", "waiting for its round slot".to_owned())]);
        let mut host = FakeHost { answers: [taken("continue")].into(), ..Default::default() };
        let again = review_stopped_with(&mut host, &input, 1, "review ended with status \"failed\": review: sse error: interrupted".to_owned(), RoundCause::Infrastructure, &mut tokens, false, false).await.unwrap();
        assert_eq!(again, ReviewStop::Again(None));
        assert_eq!(host.waits, vec![(Wait::from(WaitKind::Round), "review ended with status \"failed\": review: sse error: interrupted (cause: infrastructure)".to_owned())]);
        assert!(host.interruptions.is_empty());
    }

    #[tokio::test]
    async fn a_budget_stop_of_an_older_execution_still_waits_for_an_approve_that_resumes() {
        let input = input();
        let repo = input.repos[0].clone();
        let budget = agent_out("budget", json!({"wait_reason": crate::types::agent_budget_reason(50_000_001, 12)}), "tok-1");
        let mut host = FakeHost {
            answers: [taken("approve")].into(),
            script: [Ok(agent_out("done", json!({"summary": "continued"}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];

        let resumed = continue_after_budget_with(&mut host, &input, &repo, budget, "do the thing", 1, false, &mut tokens).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("an approve must resume the round") };
        assert_eq!(out.status, "done");
        assert_eq!(round, 2, "the continuation's round number comes back to the caller");
        assert_eq!(
            host.waits,
            vec![(Wait::older(WaitKind::Approval), "agent budget reached (50000001 tokens, 12 turns); it was still working; approve to continue, reject to stop (cause: budget)".to_owned())],
            "the old wait is an approval one, with the exact budget reason a person reads"
        );
        assert!(host.kept.is_empty(), "a budget stop keeps the worktree as it is");
        assert_eq!(host.rounds.len(), 1, "an approve runs the next round");
        let run = &host.rounds[0];
        assert!(run.resume, "the continued round keeps the worktree and transcript");
        assert_eq!(run.round, 2, "the continuation is a new round");
        assert_eq!(run.spec, "do the thing\n\ncontinue", "the same spec plus continue");
        assert_eq!(tokens, vec!["tok-1".to_owned(), "tok-2".to_owned()], "both rounds' tokens go to the history");
        assert_eq!(host.states, vec![("running", "continuing after its budget (round 2)".to_owned())]);
    }

    #[tokio::test]
    async fn an_older_execution_rejecting_its_budget_wait_or_failing_its_continuation_closes() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost { answers: [rejected()].into(), ..Default::default() };
        let mut tokens = vec!["tok-1".to_owned()];
        let closed = continue_after_budget_with(&mut host, &input, &repo, agent_out("budget", json!({"wait_reason": crate::types::agent_budget_reason(1, 1)}), "tok-1"), "do the thing", 1, false, &mut tokens).await.unwrap();
        assert!(matches!(closed, RoundEnd::Closed(_)), "a reject stops instead of continuing");
        assert!(host.rounds.is_empty(), "no round runs after a reject");

        let mut host = FakeHost::default();
        let mut tokens = Vec::new();
        let back = continue_after_budget_with(&mut host, &input, &repo, agent_out("failed", json!({}), "tok-1"), "do the thing", 1, false, &mut tokens).await.unwrap();
        assert!(matches!(back, RoundEnd::Agent { .. }) && host.waits.is_empty(), "a failed round is the caller's to handle under the old rule");

        let mut host = FakeHost { answers: [taken("approve"), taken("approve")].into(), script: [Err(activity_died())].into(), ..Default::default() };
        let mut tokens = vec!["tok-1".to_owned()];
        let closed = continue_after_budget_with(&mut host, &input, &repo, agent_out("budget", json!({"wait_reason": crate::types::agent_budget_reason(1, 1)}), "tok-1"), "do the thing", 1, false, &mut tokens).await.unwrap();
        assert!(matches!(closed, RoundEnd::Closed(_)), "an approve at a failed continuation closes, as it did");
        assert_eq!(host.waits.len(), 2, "the budget wait, then the failed continuation's");
        assert_eq!(host.kept, vec!["activity: the continued agent round failed (round 2): Payload conversion failed: Wrong encoding".to_owned()]);
        assert_eq!(host.closed, vec!["the continued agent round failed (round 2): Payload conversion failed: Wrong encoding; no agent report to continue from".to_owned()]);
        assert!(host.interruptions.is_empty() && host.resumings.is_empty(), "the old loop never counts or resumes by itself");
    }

    #[tokio::test]
    async fn an_older_executions_budget_wait_takes_a_continue_too() {
        let input = input();
        let repo = input.repos[0].clone();
        let budget = agent_out("budget", json!({"wait_reason": crate::types::agent_budget_reason(50_000_001, 12)}), "tok-1");
        let mut host = FakeHost {
            answers: [taken("continue")].into(),
            script: [Ok(agent_out("done", json!({"summary": "continued"}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];

        let resumed = continue_after_budget_with(&mut host, &input, &repo, budget, "do the thing", 1, false, &mut tokens).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("a continue must resume the round") };
        assert_eq!((out.status.as_str(), round), ("done", 2));
        assert_eq!(
            host.waits,
            vec![(Wait::older(WaitKind::Approval), "agent budget reached (50000001 tokens, 12 turns); it was still working; approve to continue, reject to stop (cause: budget)".to_owned())],
            "the older wait keeps the budget sentence a person read before the continue rule, with the class of the stop as its last field"
        );
        assert!(host.kept.is_empty(), "a budget stop is neither preserved nor reset");
        assert!(host.rounds[0].resume && host.rounds[0].round == 2, "the next round continues where the budget stopped it");
        assert_eq!(tokens, vec!["tok-1", "tok-2"]);
    }

    #[tokio::test]
    async fn an_older_executions_failed_continuation_runs_again_on_a_continue() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost {
            answers: [taken("continue"), taken("continue")].into(),
            script: [Err(activity_died()), Ok(agent_out("done", json!({"summary": "the retry reported"}), "tok-3"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];

        let resumed = continue_after_budget_with(&mut host, &input, &repo, agent_out("budget", json!({"wait_reason": crate::types::agent_budget_reason(1, 1)}), "tok-1"), "do the thing", 1, false, &mut tokens).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("a continue must run the round again: {resumed:?}") };
        assert_eq!((out.status.as_str(), round), ("done", 3), "the budget's round 2 failed; the continue runs round 3");
        assert_eq!(host.waits.len(), 2, "the budget wait, then the failed continuation's");
        assert_eq!(host.waits[1], (Wait::older(WaitKind::Approval), "the continued agent round failed (round 2): Payload conversion failed: Wrong encoding (cause: agent)".to_owned()), "the failure's own words (a failure with no chain of its own still has some), and the class of the stop");
        assert_eq!(host.kept, vec!["activity: the continued agent round failed (round 2): Payload conversion failed: Wrong encoding".to_owned()], "the failed round's work is kept before its wait, on the words without the class");
        assert_eq!(host.rounds.iter().map(|r| (r.round, r.resume)).collect::<Vec<_>>(), vec![(2, true), (3, true)], "both rounds resume the kept worktree");
        assert_eq!(tokens, vec!["tok-1", "tok-3"], "the tokens of the rounds that reported");
        assert!(host.closed.is_empty(), "nothing closed on a continue");
    }

    #[tokio::test]
    async fn a_continuation_hands_back_the_round_it_ended_on() {
        let input = input();
        let repo = input.repos[0].clone();
        let mut host = FakeHost {
            answers: [taken("continue"), taken("continue")].into(),
            script: [Ok(agent_out("budget", json!({}), "tok-2")), Ok(agent_out("done", json!({}), "tok-3"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];

        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(agent_out("budget", json!({}), "tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();

        let RoundEnd::Agent { out, round } = resumed else { panic!("a continue must resume the round") };
        assert_eq!(out.status, "done");
        assert_eq!(host.rounds.iter().map(|r| r.round).collect::<Vec<_>>(), vec![2, 3], "each continuation runs its own round");
        assert_eq!(round, 3, "the caller gets the round the continuation ended on, not the one it started from");

        let mut agent_round = round;
        agent_round += 1;
        assert_eq!(agent_round, 4, "a rework after the continuation runs round 4, never the continuation's round 3");
        let mut host = FakeHost { answers: [taken("continue")].into(), script: [Ok(agent_out("done", json!({}), "tok-4"))].into(), ..Default::default() };
        let mut tokens = vec!["tok-4".to_owned()];
        let rework = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(agent_out("budget", json!({}), "tok-4")), "do the thing", agent_round, true, &mut tokens, false, true, false).await.unwrap();
        let RoundEnd::Agent { round: rework_round, .. } = rework else { panic!("the rework's own budget wait resumes its next round") };
        assert_eq!(rework_round, 5, "a budget inside the rework counts on from the rework's round");
        assert_eq!(host.rounds[0].round, 5, "the rework's continuation runs a round no earlier round wrote");
        assert!(host.rounds[0].rework, "the continuation stays a rework round");
    }

    #[tokio::test]
    async fn a_round_its_hand_over_queued_waits_for_the_slot_and_runs_again_without_asking_a_person() {
        let input = input();
        let repo = input.repos[0].clone();
        let stopped = agent_out("failed", json!({"wait_reason": "stopped by a person"}), "tok-1");
        let mut host = FakeHost {
            slot_queue: Some("queued since 22:42: 1 running, at most 1 · 1st in line".to_owned()),
            script: [Ok(agent_out("done", json!({}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];
        let end = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(stopped), "do the thing", 1, false, &mut tokens, false, true, true).await.unwrap();
        let RoundEnd::Agent { out, round } = end else { panic!("the round runs again and ends done") };
        assert_eq!((round, out.status.as_str()), (2, "done"));
        assert!(host.waits.is_empty(), "nobody is asked: the slot is what this round waits for");
        assert_eq!(host.slots, vec![(2, false)], "it asks for its slot before it runs again");
        assert_eq!(host.rounds.len(), 1);
        assert!(host.rounds[0].resume, "it runs from the worktree the stopped round left");
        assert_eq!(host.kept, vec!["report: failed".to_owned()], "the stopped round's work is kept first");
    }

    #[tokio::test]
    async fn a_round_of_an_execution_from_before_the_queue_rule_asks_nobody_and_never_touches_the_queue() {
        let input = input();
        let repo = input.repos[0].clone();
        let stopped = agent_out("failed", json!({"wait_reason": "stopped by a person"}), "tok-1");
        let mut host = FakeHost {
            slot_queue: Some("queued since 22:42: 1 running, at most 1 · 1st in line".to_owned()),
            answers: [taken("continue")].into(),
            script: [Ok(agent_out("done", json!({}), "tok-2"))].into(),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];
        let end = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(stopped), "do the thing", 1, false, &mut tokens, false, false, false).await.unwrap();
        let RoundEnd::Agent { out, round } = end else { panic!("the person's continue runs the round again") };
        assert_eq!((round, out.status.as_str()), (2, "done"));
        assert_eq!(host.waits.len(), 1, "the stopped round waits for a person, as it did before the queue rule");
        assert_eq!(host.slot_queue.as_deref(), Some("queued since 22:42: 1 running, at most 1 · 1st in line"), "an execution from before the marker never reads the queue");
        assert_eq!(host.released, 0, "and it gives up no place it never asked for");
    }

    #[tokio::test]
    async fn a_round_that_ends_done_while_its_ticket_is_queued_gives_up_the_queue_place() {
        let input = input();
        let repo = input.repos[0].clone();
        let stopped = agent_out("done", json!({}), "tok-1");
        let mut host = FakeHost {
            slot_queue: Some("queued since 22:42: 1 running, at most 1 · 1st in line".to_owned()),
            ..Default::default()
        };
        let mut tokens = vec!["tok-1".to_owned()];
        let end = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(stopped), "do the thing", 1, false, &mut tokens, false, true, true).await.unwrap();
        let RoundEnd::Agent { out, round } = end else { panic!("the round ended done") };
        assert_eq!((round, out.status.as_str()), (1, "done"));
        assert_eq!(host.released, 1, "the round finished before the stop it was given, so it gives its place up");
        assert!(host.waits.is_empty() && host.rounds.is_empty(), "nobody is asked and no round runs again");
    }

    struct KeepingHost {
        inner: FakeHost,
        patch: std::path::PathBuf,
    }

    impl RoundHost for KeepingHost {
        async fn await_slot(&mut self, input: &TaskInput, round: i64, rework: bool) -> Result<(), Cancelled> {
            self.inner.await_slot(input, round, rework).await
        }

        async fn slot_queue(&mut self, input: &TaskInput) -> Result<Option<String>, Cancelled> {
            self.inner.slot_queue(input).await
        }

        async fn slot_release(&mut self, input: &TaskInput) -> Result<(), Cancelled> {
            self.inner.slot_release(input).await
        }

        async fn run_agent(&mut self, input: AgentIn) -> Result<AgentOut, ActivityExecutionError> {
            self.inner.run_agent(input).await
        }

        async fn interrupted(&mut self, input: &TaskInput, kind: &str, round: i64, why: &str, cause: RoundCause) -> Result<i64, Cancelled> {
            self.inner.interrupted(input, kind, round, why, cause).await
        }

        async fn wait_ruling(&mut self, input: &TaskInput, reason: String, token_ids: Vec<String>, wait: Wait) -> Result<WaitEnd, Cancelled> {
            self.inner.wait_ruling(input, reason, token_ids, wait).await
        }

        async fn preserve_wip(&mut self, _input: &TaskInput, _why: &str) -> Result<(), Cancelled> {
            Ok(())
        }

        async fn preserve_report(&mut self, input: &TaskInput, status: &str, summary: &str, _report: &Value, _agent_activity: Option<i64>) -> Result<(), Cancelled> {
            for r in &input.repos {
                let branch = format!("sandbar/{}", input.task);
                crate::worktrees::keep_uncommitted(std::path::Path::new(&r.worktree), &branch, status, summary, &self.patch).unwrap();
            }
            self.inner.kept.push(format!("report: {status}"));
            Ok(())
        }

        async fn close_canceled(&mut self, input: &TaskInput, reason: String, token_ids: Vec<String>) -> Result<RunResult, Cancelled> {
            self.inner.close_canceled(input, reason, token_ids).await
        }

        fn set_state(&mut self, state: &'static str, detail: &str) {
            self.inner.set_state(state, detail);
        }

        fn set_resuming(&mut self, state: &'static str, detail: &str, resuming: Resuming) {
            self.inner.set_resuming(state, detail, resuming);
        }
    }

    #[tokio::test]
    async fn a_stalled_rounds_uncommitted_work_is_still_in_the_worktree_the_continuation_resumes() {
        let d = crate::test_dir("workflow-kept-worktree");
        let repo_dir = d.join("app");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let g = |dir: &std::path::Path, a: &[&str]| crate::project::git(dir, a).unwrap();
        g(&repo_dir, &["init", "-q", "-b", "main"]);
        std::fs::write(repo_dir.join("f"), "one").unwrap();
        g(&repo_dir, &["add", "-A"]);
        g(&repo_dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "one"]);
        let base = g(&repo_dir, &["rev-parse", "HEAD"]);
        let task = "261203-l6S0";
        std::fs::create_dir_all(d.join("run")).unwrap();
        let wt = crate::types::task_worktree_dir(&d.join("run").parent().unwrap().join(task), task, "app");
        crate::worktrees::create(&repo_dir, &wt, &base).unwrap();

        let half = "one\nhalf done when the round stalled";
        std::fs::write(wt.join("f"), half).unwrap();
        let mut input = input();
        input.task = task.into();
        input.repos[0].base_commit = base.clone();
        input.repos[0].worktree = wt.to_string_lossy().into_owned();
        input.run_dir = d.join("run").to_string_lossy().into_owned();
        let repo = input.repos[0].clone();
        let stall = agent_out("failed", json!({"wait_reason": crate::types::stall_reason(300)}), "tok-1");
        let mut host = KeepingHost {
            inner: FakeHost { answers: [taken("continue")].into(), script: [Ok(agent_out("done", json!({}), "tok-2"))].into(), ..Default::default() },
            patch: d.join("run").join("agent-wip.patch"),
        };
        let mut tokens = vec!["tok-1".to_owned()];

        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(stall), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();

        let RoundEnd::Agent { round, .. } = resumed else { panic!("a continue runs the next round") };
        assert_eq!(round, 2);
        assert_eq!(host.inner.waits, vec![(Wait::from(WaitKind::Round), "stalled for 300 s: no model call or tool result (cause: stall)".to_owned())]);
        assert_eq!(host.inner.kept, vec!["report: failed".to_owned()], "the stalled round's work was kept before the wait");
        assert_eq!(host.inner.rounds.len(), 1, "the next round ran");
        assert!(host.inner.rounds[0].resume, "and it is the resuming kind: the runtime keeps HEAD and the uncommitted work");
        assert_eq!(host.inner.rounds[0].repo.worktree, wt.to_string_lossy(), "in the same worktree");

        assert_eq!(std::fs::read_to_string(wt.join("f")).unwrap(), half, "the working tree still holds the stalled round's change");
        assert_eq!(g(&wt, &["rev-parse", "HEAD"]).as_str(), base, "and HEAD did not move");
        assert!(!g(&wt, &["status", "--porcelain"]).trim().is_empty(), "the worktree is dirty, as a resumed round expects");
        let on_branch = g(&repo_dir, &["show", &format!("sandbar/{task}:f")]);
        assert!(on_branch.contains("half done"), "a copy of the work is on the task's branch: {on_branch}");

        let mut host = KeepingHost {
            inner: FakeHost { script: [Ok(agent_out("done", json!({}), "tok-2"))].into(), ..Default::default() },
            patch: d.join("run").join("agent-wip.patch"),
        };
        let mut tokens = Vec::new();
        let resumed = continue_round_with(&mut host, &input, &repo, StoppedRound::Reported(interrupted_out("tok-1")), "do the thing", 1, false, &mut tokens, false, true, false).await.unwrap();
        let RoundEnd::Agent { round, .. } = resumed else { panic!("the retry runs the next round") };
        assert_eq!(round, 2);
        assert!(host.inner.kept.is_empty(), "an automatic resume keeps nothing on the side: the worktree is the kept work");
        assert!(host.inner.rounds[0].resume && host.inner.rounds[0].repo.worktree == wt.to_string_lossy(), "the retry is the resuming kind, in the same worktree");
        assert_eq!(std::fs::read_to_string(wt.join("f")).unwrap(), half, "the working tree is as the interrupted round left it");
        assert_eq!(g(&wt, &["rev-parse", "HEAD"]).as_str(), base, "and HEAD did not move");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_budget_sentence_names_continue_and_the_rest_of_a_reason_stays() {
        let budget = json!({"wait_reason": crate::types::agent_budget_reason(50_000_001, 12)});
        assert_eq!(
            round_wait_reason("budget", &budget),
            "agent budget reached (50000001 tokens, 12 turns); it was still working; continue to resume the round, reject to stop (cause: budget)"
        );
        assert_eq!(round_wait_reason("failed", &json!({"wait_reason": crate::types::stall_reason(300)})), "stalled for 300 s: no model call or tool result (cause: stall)");
        assert_eq!(round_wait_reason("failed", &json!({"error": "container died"})), "run_agent ended with status \"failed\": container died (cause: agent)");
        assert_eq!(round_wait_reason("failed", &json!({"wait_reason": "stopped by a person"})), "stopped by a person (cause: agent)");
        assert_eq!(continue_spec("do the thing\n"), "do the thing\n\ncontinue");

        let quota = json!({"error": QUOTA_429});
        assert_eq!(
            round_wait_reason("failed", &quota),
            format!("run_agent ended with status \"failed\" (infrastructure: the model provider's usage limit, which resets at 2026-12-04 06:26:18): {QUOTA_429} (cause: infrastructure)")
        );
        assert_eq!(stop_cause("failed", &quota).reset_at.as_deref(), Some("2026-12-04 06:26:18"), "the same words classify the stop for the row and the task view");
        assert_eq!(stop_cause("failed", &quota).class, RoundCause::Infrastructure);

        let heartbeat = agent_activity_failure(&activity_died(), false, 1).0;
        assert!(heartbeat.starts_with("run_agent failed: "), "{heartbeat}");
        assert_eq!(report_tail(&json!({"summary": " Stopped. "})), ": Stopped.");
        assert_eq!(agent_summary(&json!({"summary": " Kept. "})), "Kept.");
        let said = round_wait_reason("failed", &json!({"error": "agent: http error 502: Bad Gateway", "cause": "infrastructure"}));
        assert_eq!(cause_of_reason(&said), Some(RoundCause::Infrastructure));
        assert_eq!(reason_without_cause(&said), "run_agent ended with status \"failed\": agent: http error 502: Bad Gateway");
    }

    #[derive(Default)]
    struct FakeLatch {
        signals: std::collections::VecDeque<Decision>,
        latched: Option<Decision>,
        waits: usize,
    }

    impl DecisionLatch for FakeLatch {
        async fn wait_latched(&mut self, _what: &str) -> Result<(), Cancelled> {
            self.waits += 1;
            match self.signals.pop_front() {
                Some(d) => {
                    self.latched = Some(d);
                    Ok(())
                }
                None => Err(Cancelled { during: "approval".into(), reason: "cancelled in the test".into() }),
            }
        }

        fn latched(&self) -> Option<Decision> {
            self.latched.clone()
        }

        fn unlatch(&mut self) {
            self.latched = None;
        }
    }

    #[tokio::test]
    async fn an_approve_at_a_stalled_rounds_wait_is_dropped_and_the_task_keeps_waiting() {
        let approve = Decision { decision: "approve".into(), reason: None, actor: Some("ui".into()) };
        let mut latch = FakeLatch { signals: [approve.clone(), Decision { decision: "continue".into(), reason: None, actor: Some("ui".into()) }].into(), ..Default::default() };
        let taken = await_decision_on(&mut latch, Wait::from(WaitKind::Round), "a stopped round waited").await.unwrap();
        assert_eq!(taken.decision, "continue", "the approve never ends the wait; the continue does");
        assert_eq!(latch.waits, 2, "the wait went on until a decision it takes");
        assert!(latch.latched.is_none(), "the decision is consumed, ready for a later wait");

        let mut latch = FakeLatch { signals: [approve.clone(), Decision::default()].into(), ..Default::default() };
        let err = await_decision_on(&mut latch, Wait::from(WaitKind::Rework), "the limit waited").await.unwrap_err();
        assert_eq!(err.reason, "cancelled in the test", "at the limit an approve is dropped too, and so is an empty decision");
        assert_eq!(latch.waits, 3, "after each dropped decision the wait starts again");
        let mut latch = FakeLatch { signals: [approve.clone()].into(), ..Default::default() };
        assert_eq!(await_decision_on(&mut latch, Wait::from(WaitKind::Approval), "waiting for approval").await.unwrap().decision, "approve", "a clean review waits for the approve that lands");
        assert_eq!(latch.waits, 1);
        let mut latch = FakeLatch { signals: [Decision { decision: "continue".into(), ..Default::default() }, approve.clone()].into(), ..Default::default() };
        assert_eq!(await_decision_on(&mut latch, Wait::from(WaitKind::Approval), "waiting for approval").await.unwrap().decision, "approve", "a continue at the approval gate is dropped");

        let continue_ = Decision { decision: "continue".into(), reason: None, actor: Some("ui".into()) };
        let mut latch = FakeLatch { signals: [approve.clone(), continue_.clone()].into(), ..Default::default() };
        assert_eq!(await_decision_on(&mut latch, Wait::older(WaitKind::Approval), "a stopped round waited").await.unwrap().decision, "approve", "an older wait still ends on its approve");
        assert_eq!(await_decision_on(&mut latch, Wait::older(WaitKind::Approval), "a stopped round waited").await.unwrap().decision, "continue", "and on a continue");
        assert_eq!(latch.waits, 2, "each taken decision ends its wait");

        for wait in [Wait::from(WaitKind::Approval), Wait::from(WaitKind::Round), Wait::from(WaitKind::Rework), Wait::older(WaitKind::Approval)] {
            let mut latch = FakeLatch { signals: [Decision { decision: "reject".into(), reason: Some("not wanted".into()), actor: None }].into(), ..Default::default() };
            let taken = await_decision_on(&mut latch, wait, "waiting").await.unwrap();
            assert_eq!((taken.decision.as_str(), taken.reason.as_deref()), ("reject", Some("not wanted")), "{wait:?}");
        }
        let mut latch = FakeLatch::default();
        let err = await_decision_on(&mut latch, Wait::from(WaitKind::Round), "a stopped round waited").await.unwrap_err();
        assert_eq!((err.during.as_str(), err.reason.as_str()), ("approval", "cancelled in the test"), "the cancellation while waiting ends the run, as the wait reports it");
    }

    #[test]
    fn each_wait_takes_only_its_own_decisions() {
        assert!(WaitKind::Approval.accepts("approve") && WaitKind::Approval.accepts("reject"));
        assert!(!WaitKind::Approval.accepts("continue"), "a continue at the approval gate is not a decision");
        for kind in [WaitKind::Round, WaitKind::Rework, WaitKind::Rebase] {
            assert!(kind.accepts("continue") && kind.accepts("reject"), "{kind:?}");
            assert!(!kind.accepts("approve"), "{kind:?}: an approve never lands a stopped round, a blocked review, or a conflict");
            assert!(kind.continues());
        }
        assert!(!WaitKind::Approval.continues());
        let older = Wait::older(WaitKind::Approval);
        assert!(older.accepts("approve") && older.accepts("continue") && older.accepts("reject"), "the older stopped-round wait");
        assert!(!older.accepts("cancel"), "a decision that is none of the three is dropped, as everywhere");
        assert!(!Wait::from(WaitKind::Approval).accepts("continue"), "the landing gate is not an older stopped-round wait");
        assert_eq!(Wait::from(WaitKind::Round), Wait { kind: WaitKind::Round, older: false });
        assert_eq!(Wait::older(WaitKind::Approval), Wait { kind: WaitKind::Approval, older: true });
        assert_eq!(WaitKind::parse("approval"), Some(WaitKind::Approval));
        assert_eq!(WaitKind::parse("round"), Some(WaitKind::Round));
        assert_eq!(WaitKind::parse("rework"), Some(WaitKind::Rework));
        assert_eq!(WaitKind::parse("rebase"), Some(WaitKind::Rebase));
        assert_eq!(WaitKind::parse("something-else"), None, "a run that says nothing, or something unknown, is not a continue wait");
        assert_eq!((WaitKind::Round.as_str(), WaitKind::Rework.as_str(), WaitKind::Approval.as_str(), WaitKind::Rebase.as_str()), ("round", "rework", "approval", "rebase"));
    }

    #[tokio::test]
    async fn a_continue_at_a_wait_a_stopped_landing_opened_ends_it_as_the_approve_does() {
        let said = |d: &str| Decision { decision: d.into(), reason: None, actor: Some("Orca".into()) };
        for first in ["continue", "approve"] {
            let mut latch = FakeLatch { signals: [said(first), said("continue")].into(), ..Default::default() };
            let taken = await_decision_on(&mut latch, landing_retry_wait(), "waiting for approval").await.unwrap();
            assert_eq!(taken.decision, first, "each ends the wait: the landing is tried again");
            assert_eq!(latch.waits, 1, "nothing is dropped");
            assert!(latch.latched.is_none(), "the decision is consumed");
            let taken = await_decision_on(&mut latch, landing_retry_wait(), "waiting for approval").await.unwrap();
            assert_eq!(taken.decision, "continue", "and the wait the next stop opens takes a continue too");
            assert_eq!(latch.waits, 2);
        }
        let mut latch = FakeLatch { signals: [Decision { decision: "reject".into(), reason: Some("not wanted".into()), actor: None }].into(), ..Default::default() };
        let taken = await_decision_on(&mut latch, landing_retry_wait(), "waiting for approval").await.unwrap();
        assert_eq!((taken.decision.as_str(), taken.reason.as_deref()), ("reject", Some("not wanted")));
    }
