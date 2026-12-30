    use super::*;

    fn result(close_state: &str, history_error: Option<&str>) -> RunResult {
        RunResult {
            close_state: close_state.into(),
            reason: None,
            landed: vec![("app".into(), "c1".into())],
            history_error: history_error.map(str::to_owned),
        }
    }

    #[test]
    fn a_run_whose_close_could_not_write_its_history_ends_failed() {
        assert!(run_end(result("completed", None)).is_ok(), "a close that wrote its history is a successful run");

        let ended = run_end(result("completed", Some("refs/heads/main is not inside /ws/knowledge/history")));
        assert!(matches!(ended, Err(temporalio_sdk::WorkflowTermination::Failed(_))), "not a success: {ended:?}");
        let ended = run_end(result("canceled", Some("git commit failed")));
        assert!(matches!(ended, Err(temporalio_sdk::WorkflowTermination::Failed(_))), "a canceled close without history is not a success either");
    }
