    use super::*;

    fn decision(d: &str) -> Decision {
        Decision { decision: d.into(), reason: None, actor: Some("host".into()) }
    }

    #[test]
    fn the_wait_after_a_red_landing_takes_a_continue_and_only_a_continue_starts_a_round() {
        let recorded = red_landing_wait(true);
        assert_eq!(recorded, Wait::from(WaitKind::Rework), "a new execution opens the wait as a rework one");
        assert!(recorded.accepts("continue") && recorded.accepts("reject"), "{recorded:?}");
        assert!(!recorded.accepts("approve"), "nothing lands on an approve while red");
        let inflight = red_landing_wait(false);
        assert_eq!(inflight.kind, WaitKind::Approval, "an execution already waiting there keeps the word it recorded");
        assert!(inflight.accepts("continue"), "and takes the continue, the way out it did not have");
        assert!(inflight.accepts("approve") && inflight.accepts("reject"), "and still takes the approve a recorded history may hold, so its replay is the same run");

        for (said, rework, next) in [("continue", true, RedLandingNext::OneMoreRound), ("continue", false, RedLandingNext::RetryLanding), ("approve", true, RedLandingNext::RetryLanding), ("reject", true, RedLandingNext::RetryLanding)] {
            assert_eq!(red_landing_next(&decision(said), rework), next, "{said}, rounds rework {rework}");
        }
        assert!(WaitKind::Rework.continues() && !WaitKind::Approval.continues(), "the view offers the continue from the kind alone");
    }

    #[test]
    fn a_landing_that_stopped_waits_on_a_continue_beside_the_approve() {
        let wait = landing_retry_wait();
        assert_eq!(wait.kind, WaitKind::Approval, "the state query of an execution already waiting there keeps saying approval; the rows say what it is");
        assert_eq!(wait, Wait::older(WaitKind::Approval), "its kind's own decisions, and a continue beside them");
        assert!(wait.accepts("continue") && wait.accepts("approve") && wait.accepts("reject"), "{wait:?}");
        assert!(!wait.accepts("cancel"), "a decision that is none of the three is dropped, as everywhere");
        assert!(!Wait::from(WaitKind::Approval).accepts("continue"), "the landing gate itself still takes no continue");
    }
