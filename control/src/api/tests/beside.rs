    use super::*;

    fn row(id: i64, kind: &str, status: Option<&str>, result: Value) -> crate::store::ActivityRow {
        crate::store::ActivityRow {
            id,
            task_id: "t".into(),
            kind: kind.into(),
            round: Some(1),
            started_at: String::new(),
            elapsed_s: Some(0.0),
            tokens: None,
            turns: None,
            status: status.map(str::to_owned),
            result: Some(result),
            attempts: None,
            reason: None,
            attempt: Some(1),
        }
    }

    #[tokio::test]
    async fn at_the_rework_limit_of_a_measuring_whose_review_ended_clean_the_rows_offer_the_continue_not_the_approve() {
        let rework = json!({"state": "awaiting_ruling", "detail": "verification still red after 5 rounds", "reds": ["control-tests: red"], "waiting_approval": true, "round_active": false, "waiting_for": "rework"});
        let rows = vec![
            row(1, "agent", Some("done"), json!({})),
            row(2, "verify:control-tests:app", Some("red"), json!({"verdict": "red"})),
            row(3, "review", Some("done"), json!({"kind": "review", "status": "done", "findings": [], "notes": []})),
            row(4, "verify:no-secrets:app", Some("green"), json!({"verdict": "green"})),
            row(5, "approval", None, Value::Null),
        ];
        assert_eq!(waiting_for(&rows, said_by_run(Some(&rework))), Some(WaitKind::Rework), "the suite and the review run together: a clean review row after a red receipt is not the landing's approval");
        assert_eq!(waiting_for(&rows, Some(WaitKind::Approval)), Some(WaitKind::Approval), "where a run's own word is missing or older, the rows alone still read a clean review as the approval it always was: only the run that says rework is backed by the red receipt");
        let e = decision_refusal("t9", "approve", waiting_for(&rows, said_by_run(Some(&rework)))).expect("a red receipt at the limit is not approved");
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "review-still-blocking"));
        assert!(decision_refusal("t9", "continue", waiting_for(&rows, Some(WaitKind::Rework))).is_none(), "a continue runs one more rework round");

        let clean = json!({"state": "awaiting_ruling", "detail": "waiting for approval", "reds": [], "waiting_approval": true, "round_active": false, "waiting_for": "approval"});
        let rows = vec![
            row(1, "agent", Some("done"), json!({})),
            row(2, "verify:control-tests:app", Some("green"), json!({"verdict": "green"})),
            row(3, "review", Some("done"), json!({"kind": "review", "status": "done", "findings": [], "notes": []})),
            row(4, "verify:no-secrets:app", Some("green"), json!({"verdict": "green"})),
            row(5, "approval", None, Value::Null),
        ];
        assert_eq!(waiting_for(&rows, said_by_run(Some(&clean))), Some(WaitKind::Approval), "both green at one measuring: the person's approve lands");
        assert!(decision_refusal("t9", "approve", Some(WaitKind::Approval)).is_none());

        let again = vec![
            row(1, "verify:control-tests:app", Some("red"), json!({"verdict": "red"})),
            row(2, "approval", Some("continued"), json!({"decision": "continue"})),
            row(3, "agent", Some("done"), json!({})),
            row(4, "verify:control-tests:app", Some("green"), json!({"verdict": "green"})),
            row(5, "approval", None, Value::Null),
        ];
        assert_eq!(waiting_for(&again, Some(WaitKind::Approval)), Some(WaitKind::Approval), "a red before the wait the person already answered does not outlive the round that ran after it");
    }
