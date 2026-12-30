    use super::*;

    #[test]
    fn every_activity_declares_an_explicit_retry_policy() {
        let mut listing = String::from("activity -> retry policy:\n");
        let mut missing = Vec::new();
        for (name, options) in ACTIVITY_POLICIES {
            let o = options();
            let policy = o.retry_policy.as_ref();
            let line = match policy {
                Some(p) => format!("maximum_attempts={:?} non_retryable={:?} heartbeat={:?}", p.maximum_attempts(), p.non_retryable_error_types(), o.heartbeat_timeout.map(|d| d.as_secs())),
                None => "NONE".to_owned(),
            };
            listing.push_str(&format!("  {name}: {line}\n"));
            if policy.is_none() {
                missing.push(*name);
            }
        }
        assert!(missing.is_empty(), "activities without an explicit retry policy: {missing:?}\n{listing}");
        eprint!("{listing}");
    }

    #[test]
    fn the_land_only_step_is_scheduled_with_room_for_its_wait() {
        let o = land_only_options();
        let temporalio_workflow::ActivityCloseTimeouts::StartToClose(budget) = o.close_timeouts else { panic!("land_only is bounded by a start-to-close budget") };
        let budget = budget.as_secs();
        let wait = crate::activities::land_only::TURN_WAIT_LIMIT_S;
        assert!(budget > wait, "the budget {budget} s must outlast the {wait} s wait");
        assert_eq!(budget, wait + 120, "the wait's bound plus the quick budget for the examination and the commit");
        assert_eq!(o.retry_policy.expect("an explicit retry policy").maximum_attempts(), 3, "a worker that dies mid-wait is retried, on a row of its own");
        assert_eq!(o.heartbeat_timeout, None, "no heartbeat timeout: the step records its progress as heartbeats (a cancel reaches it that way), but the examination and the commit run without one, so the start-to-close budget stays the only server-side bound");
        let source = include_str!("land_only.rs");
        let lines: Vec<&str> = source.lines().collect();
        let at = lines.iter().position(|l| l.trim_start().starts_with("Acts::land_only,")).expect("the land-only workflow schedules the step");
        assert!(lines[at + 1].trim_start().starts_with("LandOnlyIn {"), "the input follows the activity: {}", lines[at + 1]);
        assert_eq!(lines[at + 2].trim(), "land_only_options(),", "the step is scheduled with land_only_options(): {}", lines[at + 2]);
    }

    #[test]
    fn the_slot_wait_is_one_heartbeat_activity_without_a_time_limit() {
        let o = slot_wait_options();
        let temporalio_workflow::ActivityCloseTimeouts::StartToClose(budget) = o.close_timeouts else { panic!("the wait is bounded by a start-to-close budget") };
        assert_eq!(budget, Duration::from_secs(UNBOUNDED_ACTIVITY_S), "one activity lasts the whole wait: it is never cut into slices that would each write events");
        assert_eq!(o.heartbeat_timeout, Some(Duration::from_secs(crate::types::HEARTBEAT_TIMEOUT_S)), "a worker that dies mid-wait is found out by its heartbeat, so the wait is retried instead of sitting on a dead attempt");
        let p = o.retry_policy.expect("an explicit retry policy");
        assert_eq!(p.maximum_attempts(), 0, "no attempt limit: a serve that restarts many times never ends a queued task's wait");
        assert_eq!(p.maximum_interval(), Some(Duration::from_secs(30)), "a retried wait comes back within half a minute");
        assert!(p.non_retryable_error_types().contains(&crate::activities::slot_wait::SLOT_WAIT_REFUSED.to_owned()), "only a task that is gone or closed refuses the wait for good: {:?}", p.non_retryable_error_types());

        let source = include_str!("slot_wait.rs");
        let lines: Vec<&str> = source.lines().collect();
        let waits: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains("Acts::round_slot_wait,")).map(|(i, _)| i).collect();
        assert_eq!(waits.len(), 2, "the quickdev and the merge workflow each schedule the wait once: {waits:?}");
        for at in waits {
            assert!(lines[at + 1].trim_start().starts_with("RoundSlotIn {"), "the input follows the activity: {}", lines[at + 1]);
            assert_eq!(lines[at + 2].trim(), "slot_wait_options(),", "the wait is scheduled with slot_wait_options(): {}", lines[at + 2]);
        }
        let timers: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.contains("ROUND_SLOT_POLL_S")).map(|(i, _)| i).collect();
        assert_eq!(timers.len(), 2, "the two-second timer belongs to the pause of the old loop only: {timers:?}");
        for at in timers {
            let owner = lines[..at].iter().rev().find(|l| l.trim_start().starts_with("async fn ")).map(|l| l.trim().to_owned()).unwrap_or_default();
            assert!(owner.starts_with("async fn pause_slot"), "the timer at line {} sits in the old loop's pause, not in the wait: {owner}", at + 1);
        }
        for (name, text) in [("quickdev.rs", include_str!("quickdev.rs")), ("merge.rs", include_str!("merge.rs"))] {
            assert!(!text.contains("ROUND_SLOT_POLL_S"), "{name} no longer polls with a timer");
            assert!(text.contains("await_slot_on(&mut "), "{name} waits through the shared slot latch");
        }
    }
