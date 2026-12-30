    use super::*;

    #[test]
    fn a_blocked_report_reason_has_the_summary_and_every_open_question_under_it() {
        let report = json!({
            "summary": "Implemented the change but could not reach the knowledge repository.",
            "open_questions": ["Should the knowledge edit be done by someone with access?", "Is the second question preserved?"]
        });
        let reason = agent_report_reason("blocked", &report);
        assert!(reason.starts_with("run_agent ended with status \"blocked\": Implemented the change"), "{reason}");
        assert!(reason.contains("\nOpen questions:"), "{reason}");
        assert!(reason.contains("\n- Should the knowledge edit be done by someone with access?"), "{reason}");
        assert!(reason.contains("\n- Is the second question preserved?"), "{reason}");
        assert_eq!(agent_summary(&report), "Implemented the change but could not reach the knowledge repository.");
        assert!(reason.lines().next().unwrap().ends_with(" (cause: agent)"), "{reason}");
    }

    #[test]
    fn a_later_round_that_needs_no_change_is_not_sent_back() {
        let out = |status: &str, report: Value| AgentOut { status: status.into(), commit: None, report, session: String::new(), token_id: String::new(), activity_id: 0, round: 2, rework: true };
        assert!(!round_needs_a_change(Some(&out("done", json!({"no_change": "ready"})))), "a resolution round whose tree already holds the resolution has nothing to change");
        assert!(round_needs_a_change(Some(&out("done", json!({"no_change": "not_ready"})))), "a tree the round could not leave ready still fails");
        assert!(round_needs_a_change(Some(&out("done", json!({})))), "a done report that does not say the tree was ready keeps the old rule");
        assert!(round_needs_a_change(Some(&out("failed", json!({"no_change": "ready"})))), "only a done report is a round that changed nothing");
        assert!(round_needs_a_change(None), "a round with no report is not a ready tree");
    }

    #[test]
    fn a_first_round_that_changed_nothing_closes_and_a_later_ready_round_does_not() {
        let out = |status: &str, commit: Option<&str>, report: Value| AgentOut { status: status.into(), commit: commit.map(str::to_owned), report, session: String::new(), token_id: String::new(), activity_id: 0, round: 1, rework: false };
        let first = out("done", None, json!({"files_changed": []}));
        assert_eq!(close_reason_for_no_commit(&first, 1), Some("the agent changed nothing".to_owned()), "the first round's unchanged worktree still closes the task");
        let later = out("done", None, json!({"files_changed": [], "no_change": "ready"}));
        assert_eq!(close_reason_for_no_commit(&later, 2), None, "a later round whose tree already holds the resolution goes on");
        let not_ready = out("done", None, json!({"files_changed": [], "no_change": "not_ready"}));
        assert_eq!(close_reason_for_no_commit(&not_ready, 2), Some("run_agent ended with status \"done\" but produced no commit".to_owned()), "a later report that is not ready does not invent a commit");
        let committed = out("done", Some("c1"), json!({"files_changed": ["calc.py"]}));
        assert_eq!(close_reason_for_no_commit(&committed, 1), None, "a committed round is not a no-commit close");
    }

    #[test]
    fn a_failed_agent_with_no_report_still_names_the_failure() {
        let reason = agent_report_reason("failed", &Value::Null);
        assert_eq!(reason, "run_agent ended with status \"failed\" without a report (cause: agent)");
        let with_error = agent_report_reason("failed", &json!({"error": "container died"}));
        assert_eq!(with_error, "run_agent ended with status \"failed\": container died (cause: agent)");
        assert_eq!(reason_without_cause(&with_error), "run_agent ended with status \"failed\": container died");
    }

    #[test]
    fn a_budget_stop_reason_is_the_runtimes_own_sentence_and_a_stopped_round_keeps_its_words() {
        let report = json!({"wait_reason": crate::types::agent_budget_reason(50_000_001, 12), "cause": "budget"});
        assert_eq!(
            agent_report_reason("budget", &report),
            "agent budget reached (50000001 tokens, 12 turns); it was still working; approve to continue, reject to stop (cause: budget)"
        );
        assert_eq!(continue_spec("do the thing\n"), "do the thing\n\ncontinue");
        let stall = json!({"wait_reason": crate::types::stall_reason(300), "cause": "stall"});
        assert_eq!(agent_report_reason("failed", &stall), "stalled for 300 s: no model call or tool result (cause: stall)");
        let stopped = json!({"wait_reason": "stopped by a person", "cause": "agent"});
        assert_eq!(agent_report_reason("failed", &stopped), "stopped by a person (cause: agent)");
        let infra = json!({"error": "agent: sse error: interrupted", "cause": "infrastructure"});
        assert_eq!(agent_report_reason("failed", &infra), "run_agent ended with status \"failed\": agent: sse error: interrupted (cause: infrastructure)");
        assert_eq!(interrupted_wait_reason("agent: sse error: interrupted", INTERRUPT_LIMIT), "interrupted three times: agent: sse error: interrupted; continue to resume the round from its kept work, reject to stop (cause: infrastructure)");
        assert_eq!(interrupted_wait_reason("run_agent timed out", 4), "interrupted 4 times: run_agent timed out; continue to resume the round from its kept work, reject to stop (cause: infrastructure)");
        assert_eq!(resuming_words(2), "interrupted · resuming (attempt 2 of 3)");
        assert_eq!(resuming_words(INTERRUPT_LIMIT), "interrupted · resuming (attempt 3 of 3)");
        let note = interrupted_note(1, "agent: sse error: interrupted");
        assert!(note.starts_with("\n\nThe round before this one (round 1) was interrupted before it finished — agent: sse error: interrupted —"), "{note}");
        assert!(note.contains("worktree holds every change it made, uncommitted") && note.contains("git status"), "{note}");
    }

    #[test]
    fn each_class_maps_from_what_a_failed_round_said() {
        let (why, cause) = agent_failure(true, "Activity task failed");
        assert_eq!(cause, RoundCause::Infrastructure);
        assert_eq!(why, "run_agent timed out (the worker died or lost its heartbeat while the agent ran)");
        for text in ["activity Heartbeat timeout", "run_agent timed out (the worker died or lost its heartbeat)", "the worker lost its heartbeat"] {
            assert_eq!(agent_failure(false, text).1, RoundCause::Infrastructure, "{text}");
        }
        assert_eq!(crate::types::heartbeat_lost_reason(Some(7)), "heartbeat lost at step 7; resuming");
        for text in ["Activity task failed: agent: sse error: interrupted sse body: connection closed", "error sending request for url (http://127.0.0.1:8793/v1/chat/completions): connection reset by peer", "http error 502: Bad Gateway", "http error 503: Service Unavailable"] {
            assert_eq!(agent_failure(false, text).1, RoundCause::Infrastructure, "{text}");
        }
        for text in ["The agent ended without a valid final_report.", "agent: task 123 panicked with message \"index out of bounds\"", "worktree /tmp/app is dirty before the run", "agent: http error 401: token is unknown, revoked or expired"] {
            let (why, cause) = agent_failure(false, text);
            assert_eq!(cause, RoundCause::Agent, "{text}");
            assert_eq!(why, format!("run_agent failed: {text}"));
        }
        assert_eq!(round_cause_of("failed", &json!({"error": "agent: sse error: interrupted", "cause": "infrastructure"})), RoundCause::Infrastructure);
        assert_eq!(round_cause_of("budget", &json!({})), RoundCause::Budget);
        assert_eq!(round_cause_of("blocked", &json!({"summary": "the knowledge repository is not reachable"})), RoundCause::Agent, "a report the agent wrote itself is its own end, whatever it says");
        assert_eq!(round_cause_of("failed", &json!({"wait_reason": "stalled for 300 s: no model call or tool result"})), RoundCause::Stall);
        assert_eq!(round_cause_of("failed", &json!({"error": "agent round timed out after 3600 s"})), RoundCause::Budget);
        assert_eq!(round_cause_of("failed", &json!({"error": "agent: task 7 panicked"})), RoundCause::Agent);
        assert_eq!(round_cause_of("failed", &Value::Null), RoundCause::Agent);
        let review = |report: Value| ReviewOut { status: "failed".into(), findings: Vec::new(), notes: Vec::new(), report, session: String::new(), token_id: String::new(), activity_id: 0, round: 1 };
        let class_of = |out: &ReviewOut| stop_cause(&out.status, &out.report).class;
        assert_eq!(class_of(&review(json!({"error": "review activity failed: Activity task timed out"}))), RoundCause::Infrastructure, "a timeout is the worker that died, whatever else the words say");
        let out = review_activity_failed(&activity_failure("anything at all"), 2);
        assert_eq!((class_of(&out), out.round, out.status.as_str()), (RoundCause::Agent, 2, "failed"), "{:?}", out.report);
        let out = review_activity_failed(&activity_failure("Activity task timed out"), 2);
        assert_eq!(class_of(&out), RoundCause::Infrastructure, "{:?}", out.report);
        assert!(out.report["error"].as_str().unwrap().starts_with("review activity failed: ") && out.report["error"].as_str().unwrap().ends_with("Activity task timed out"), "{:?}", out.report["error"]);
        assert_eq!(class_of(&review(json!({"summary": "review: sse error: interrupted", "cause": "infrastructure"}))), RoundCause::Infrastructure);
        assert_eq!(class_of(&review(json!({"wait_reason": "stalled for 300 s: no model call or tool result"}))), RoundCause::Stall);
        assert_eq!(class_of(&review(json!({"summary": "review budget reached (1 tokens, 1 turns); it was still working; a person must decide", "cause": "budget"}))), RoundCause::Budget);
        assert_eq!(class_of(&review(json!({"summary": "could not review honestly", "cause": "agent"}))), RoundCause::Agent);
    }
