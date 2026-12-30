    use super::*;

    fn conflict() -> Vec<String> {
        vec!["rebase conflict on main (onto 73fcef7): ui/core/src/strings.rs; the worktree was restored to the approved commit c636f1e".to_owned()]
    }

    #[test]
    fn a_rebase_conflict_starts_a_resolution_round_with_the_tip_and_the_files() {
        let tips = vec!["bot/nightwatch at 73fcef7".to_owned()];
        let files = vec!["ui/core/src/strings.rs".to_owned()];
        match rebase_step("the original spec", 0, INTERRUPT_LIMIT, &conflict(), &tips, &files) {
            RebaseStep::Resolve { attempt, spec } => {
                assert_eq!(attempt, 1, "the first automatic resolution round");
                assert!(spec.starts_with("the original spec"), "the approved work's spec comes first: {spec}");
                assert!(spec.contains("The landing branch had moved, to bot/nightwatch at 73fcef7; merge or rebase this approved work onto it."), "the branch and the tip it must move onto are named: {spec}");
                assert!(!spec.contains("main moved"), "the round is not told that main moved when a bot's branch did: {spec}");
                assert!(spec.contains("ui/core/src/strings.rs"), "the conflicting file is named: {spec}");
                assert!(spec.contains("merge or rebase") && spec.contains("Keep both sides' intent"), "both sides' intent is kept: {spec}");
                assert!(spec.contains("run the usual verifications; the review follows"), "verify and review follow: {spec}");
            }
            RebaseStep::Wait { reason } => panic!("the first conflict must start a round, not wait: {reason}"),
        }
    }

    #[test]
    fn three_consecutive_conflicts_are_automatic_and_the_fourth_wait_names_the_files() {
        let tips = vec!["73fcef7".to_owned()];
        let files = vec!["ui/core/src/strings.rs".to_owned()];
        for used in 0..INTERRUPT_LIMIT {
            match rebase_step("the spec", used, INTERRUPT_LIMIT, &conflict(), &tips, &files) {
                RebaseStep::Resolve { attempt, .. } => assert_eq!(attempt, used + 1),
                RebaseStep::Wait { reason } => panic!("conflict {} must still resolve: {reason}", used + 1),
            }
        }
        match rebase_step("the spec", INTERRUPT_LIMIT, INTERRUPT_LIMIT, &conflict(), &tips, &files) {
            RebaseStep::Wait { reason } => {
                assert!(reason.contains("ui/core/src/strings.rs"), "the files are in words: {reason}");
                assert!(reason.contains("3 automatic resolution round(s) were tried"), "what was tried is named: {reason}");
                assert!(reason.contains("continue to try one more by hand") && reason.contains("reject to stop"), "the two decisions are named: {reason}");
                assert!(reason.ends_with("(cause: rebase)"), "the cause is its own: {reason}");
            }
            RebaseStep::Resolve { .. } => panic!("the fourth conflict must wait for a person"),
        }
    }

    #[test]
    fn a_rebase_conflict_reason_is_its_own_cause_not_an_agent_failure() {
        let reason = rebase_conflict_reason(&conflict());
        assert!(reason.contains("ui/core/src/strings.rs"), "{reason}");
        assert_eq!(cause_word_of_reason(&reason).as_deref(), Some(CAUSE_REBASE));
        let unnamed = rebase_resolution_spec("the spec", &[], &[]);
        assert!(unnamed.contains("The landing branch had moved, to its current tip;"), "{unnamed}");
        let bare = rebase_step("the spec", INTERRUPT_LIMIT, INTERRUPT_LIMIT, &[], &[], &[]);
        match bare {
            RebaseStep::Wait { reason } => assert!(reason.starts_with("rebase conflict on the landing branch (onto the landing branch's current tip): the files the rebase named; "), "{reason}"),
            RebaseStep::Resolve { .. } => panic!("at the limit the conflict waits for a person"),
        }
        assert!(rebase_conflict_reason(&[]).starts_with("rebase conflict on the landing branch; the worktree was restored"), "no branch is named main when none is known");
        assert_eq!(crate::types::round_cause_of("failed", &json!({"error": "boom"})), RoundCause::Agent, "the agent's own failure keeps its own class");
    }

    #[test]
    fn the_review_after_a_landing_conflict_resolution_gets_the_resolution_delta_behind_its_marker() {
        let src = include_str!("quickdev.rs");
        let resolving = src.lines().position(|l| l.trim() == "Self::set(ctx, \"rework\", \"resolving the rebase conflict\");").unwrap();
        let block: Vec<&str> = src.lines().skip(resolving).take(24).map(str::trim).collect();
        let diff_call = block.iter().position(|l| l.contains("Acts::resolution_review_diff")).expect("the resolution delta diff activity runs after the resolution round");
        assert!(diff_call > 3, "the resolution round's rework runs before the diff is taken");
        assert!(block[..diff_call].iter().any(|l| l.contains("bases")) || src.contains("bases: input.repos") || block.iter().any(|l| l.contains("ResolutionReviewDiffIn")));
        assert!(src.contains("if conflict_review_patch {"), "the delta activity is gated by its own patch marker");
        assert!(src.contains("}, conflict_review.take()).await? {"), "the measured path hands the context to the review beside verify");
        assert!(src.contains("conflict_resolution: conflict_review.take(),"), "the ordinary review path also carries the context");
        assert!(src.contains("conflict_review_bases = Some(") && src.contains("conflict_review_paths = files.clone();"), "only a landing rebase conflict seeds the conflict paths and pre-resolution bases");
    }
