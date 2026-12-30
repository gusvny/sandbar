    use super::*;
    use crate::store::ActivityRow;

    fn row(kind: &str, round: i64, status: Option<&str>, result: Value, reason: Option<&str>) -> ActivityRow {
        ActivityRow {
            id: 0,
            task_id: "t".into(),
            kind: kind.into(),
            round: Some(round),
            started_at: String::new(),
            elapsed_s: Some(1.0),
            tokens: None,
            turns: None,
            status: status.map(str::to_owned),
            result: Some(result),
            attempts: None,
            reason: reason.map(str::to_owned),
            attempt: Some(1),
        }
    }

    fn agent(round: i64, status: &str, commit: Option<&str>, report: Value, reason: Option<&str>) -> ActivityRow {
        row("agent", round, Some(status), json!({"status": status, "commit": commit, "report": report, "rework": round > 1, "round": round}), reason)
    }

    fn check(item: &str, verdict: &str, reason: Option<&str>, findings: Value) -> ActivityRow {
        row(&format!("verify:{item}"), 1, Some(verdict), json!({"verdict": verdict, "item": item, "repo": "sandbar", "reds": [], "findings": findings}), reason)
    }

    fn review(round: i64, status: &str, findings: Value) -> ActivityRow {
        row("review", round, Some(status), json!({"findings": findings, "notes": []}), None)
    }

    fn finding(title: &str, blocking: bool) -> Value {
        json!({"title": title, "blocking": blocking, "file": "src/a.rs", "line": 12, "detail": "the detail", "spec_quote": "", "reproduction": ""})
    }

    #[test]
    fn the_record_reads_every_round_check_and_finding_from_the_rows() {
        let acts = vec![
            agent(1, "done", Some("c1"), json!({"summary": "Round one", "files_changed": ["src/a.rs"], "verified": ["./verify.sh: green"], "not_verified": [], "open_questions": []}), None),
            check("control-tests", "green", None, json!([])),
            check("no-comments", "red", Some("verification no-comments: red (1 finding(s))"), json!([{"file": "src/a.rs", "line": 3, "rule": "comment.rs", "excerpt": "// x"}])),
            review(1, "done", json!([finding("A thing", true), finding("A remark", false)])),
            agent(2, "done", Some("c2"), json!({"summary": "Round two", "files_changed": ["src/a.rs", "src/b.rs"], "verified": [], "not_verified": [], "open_questions": [], "finding_answers": [{"title": "A thing", "disposition": "fixed", "reason": "moved it"}]}), None),
            check("control-tests", "green", None, json!([])),
            check("no-comments", "green", None, json!([])),
            review(2, "done", json!([finding("Another thing", true)])),
            row("agent", 3, None, Value::Null, None),
        ];
        let record = handover_record(&acts, &[]);
        let rounds = record["rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), 3, "{record}");
        assert_eq!((rounds[1]["round"].as_i64(), rounds[1]["status"].as_str(), rounds[1]["commit"].as_str(), rounds[1]["rework"].as_bool()), (Some(2), Some("done"), Some("c2"), Some(true)));
        assert_eq!(rounds[1]["report"]["finding_answers"][0]["title"], "A thing", "the report is the row's, untouched");
        assert_eq!(rounds[2]["status"], Value::Null, "a round still running has no status yet");
        assert_eq!(rounds[2]["report"], Value::Null);
        let checks = record["checks"].as_array().unwrap();
        assert_eq!(checks.iter().map(|c| (c["item"].as_str().unwrap(), c["verdict"].as_str().unwrap(), c["repo"].as_str().unwrap())).collect::<Vec<_>>(), vec![("control-tests", "green", "sandbar"), ("no-comments", "red", "sandbar"), ("control-tests", "green", "sandbar"), ("no-comments", "green", "sandbar")]);
        assert_eq!(checks[1]["reason"], "verification no-comments: red (1 finding(s))");
        assert_eq!(checks[1]["findings"][0]["rule"], "comment.rs");
        let reviews = record["reviews"].as_array().unwrap();
        assert_eq!(reviews.iter().map(|r| r["round"].as_i64()).collect::<Vec<_>>(), vec![Some(1), Some(2)], "{record}");
        let first = reviews[0]["findings"].as_array().unwrap();
        assert_eq!((first[0]["title"].as_str(), first[0]["disposition"].as_str(), first[0]["answer"].as_str(), first[0]["status"].as_str(), first[0]["resolved_round"].as_i64(), first[0]["answer_round"].as_i64()), (Some("A thing"), Some("fixed"), Some("moved it"), Some("resolved"), Some(2), Some(2)), "answered in round 2 and cleared by review round 2: {first:?}");
        assert_eq!((first[1]["title"].as_str(), first[1]["blocking"].as_bool(), first[1]["disposition"].clone(), first[1]["status"].as_str()), (Some("A remark"), Some(false), Value::Null, Some("resolved")));
        let latest = reviews[1]["findings"].as_array().unwrap();
        assert_eq!((latest[0]["title"].as_str(), latest[0]["blocking"].as_bool(), latest[0]["disposition"].clone(), latest[0]["status"].as_str(), latest[0]["answer_round"].clone()), (Some("Another thing"), Some(true), Value::Null, Some("open"), Value::Null), "the latest review's finding is open and unanswered: {latest:?}");
    }

    #[test]
    fn the_record_carries_the_notes_in_the_order_they_were_written() {
        let notes = vec![
            crate::store::TaskNoteRow { id: 1, task_id: "t".into(), actor: "host".into(), at: "2026-12-08T10:00:00Z".into(), text: "First.".into() },
            crate::store::TaskNoteRow { id: 2, task_id: "t".into(), actor: "nightwatch".into(), at: "2026-12-08T10:05:00Z".into(), text: "Second.".into() },
        ];
        let record = handover_record(&[], &notes);
        assert_eq!(record["notes"].as_array().unwrap().iter().map(|n| (n["actor"].as_str().unwrap(), n["at"].as_str().unwrap(), n["text"].as_str().unwrap())).collect::<Vec<_>>(), vec![("host", "2026-12-08T10:00:00Z", "First."), ("nightwatch", "2026-12-08T10:05:00Z", "Second.")]);
        assert_eq!(handover_record(&[], &[])["notes"], json!([]));
    }

    #[test]
    fn a_round_without_a_report_keeps_its_stop_reason_and_no_report() {
        let acts = vec![
            row("agent", 1, Some("failed"), json!({"status": "failed", "commit": null, "report": {"error": "agent: sse error: interrupted", "cause": "infrastructure"}}), Some("agent: sse error: interrupted")),
            row("agent", 2, Some("error"), json!({"interrupted": true}), Some("interrupted: the control plane restarted while the round ran (cause: infrastructure)")),
            row("agent", 3, Some("error"), Value::Null, None),
        ];
        let record = handover_record(&acts, &[]);
        let rounds = record["rounds"].as_array().unwrap();
        assert_eq!(rounds.iter().map(|r| (r["report"].clone(), r["reason"].as_str())).collect::<Vec<_>>(), vec![(Value::Null, Some("agent: sse error: interrupted")), (Value::Null, Some("interrupted: the control plane restarted while the round ran (cause: infrastructure)")), (Value::Null, None)]);
        assert_eq!(record["checks"], json!([]), "nothing ran");
        assert_eq!(record["reviews"], json!([]), "no review round");
        let blocked = handover_record(&[agent(1, "blocked", None, json!({"summary": "Need a decision", "open_questions": ["Which way?"]}), Some("Need a decision"))], &[]);
        assert_eq!(blocked["rounds"][0]["report"]["summary"], "Need a decision", "a blocked round handed in a report: it is shown");
    }
