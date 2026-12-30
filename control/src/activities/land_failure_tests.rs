    use super::*;

    fn application(problem: LandProblem) -> ApplicationFailure {
        match problem.into_activity_error() {
            ActivityError::Application(app) => *app,
            other => panic!("land must fail with an application failure: {other:?}"),
        }
    }

    #[test]
    fn a_landing_refusal_is_a_non_retryable_refusal() {
        let problem = LandProblem::Refused("workspace is not clean:\n M calc.py".into());
        assert!(matches!(problem, LandProblem::Refused(_)));
        let failure = application(problem);
        assert_eq!(failure.type_name(), Some(LAND_REFUSED));
        assert!(failure.is_non_retryable(), "a refusal is never rescheduled");
        assert!(failure.to_string().contains("workspace is not clean"), "{failure}");
    }

    #[test]
    fn an_infrastructure_failure_is_an_ordinary_retryable_failure() {
        let problem = LandProblem::Infrastructure(anyhow::anyhow!("cannot run git: permission denied"));
        assert!(matches!(problem, LandProblem::Infrastructure(_)));
        let failure = application(problem);
        assert_ne!(failure.type_name(), Some(LAND_REFUSED));
        assert!(!failure.is_non_retryable(), "the infrastructure failure is retried");
        assert!(failure.to_string().contains("permission denied"), "{failure}");
    }
