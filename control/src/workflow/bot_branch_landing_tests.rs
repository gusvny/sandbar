    use super::*;

    fn targets(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(r, b)| (r.to_string(), b.to_string())).collect()
    }

    #[test]
    fn a_red_reverification_after_the_rebase_lands_only_where_every_repository_lands_on_a_bot_branch() {
        let bot = targets(&[("app", "bot/nightwatch"), ("lib", "bot/nightwatch")]);
        assert!(red_after_rebase_lands(true, &bot), "no person's gate stands on a bot branch");
        let project = targets(&[("app", "main")]);
        assert!(!red_after_rebase_lands(true, &project), "a person's task keeps its approval wait");
        let mixed = targets(&[("app", "bot/nightwatch"), ("lib", "main")]);
        assert!(!red_after_rebase_lands(true, &mixed), "where any repository lands on the project's branch, the person's gate stands");
        assert!(!red_after_rebase_lands(true, &BTreeMap::new()), "nothing checked, nothing landed");
        assert!(!red_after_rebase_lands(false, &bot), "an execution that began before the rule keeps the approval wait it recorded");
    }

    #[test]
    fn a_bot_branch_is_named_by_its_prefix_and_the_merge_ticket_source_is_the_same_branch() {
        assert!(crate::types::is_bot_branch("bot/nightwatch") && crate::types::is_bot_branch(" refs/heads/bot/nightwatch "));
        assert!(!crate::types::is_bot_branch("main") && !crate::types::is_bot_branch("bot") && !crate::types::is_bot_branch("robots/x"));
        assert_eq!(crate::types::bot_branch("nightwatch"), "bot/nightwatch");
        assert_eq!(crate::types::bot_name_of_branch("bot/nightwatch"), Some("nightwatch"));
        assert_eq!(crate::types::bot_name_of_branch(" refs/heads/bot/Orca "), Some("Orca"), "the bot whose change a landing commits is read off the branch");
        assert_eq!(crate::types::bot_name_of_branch("main"), None);
        assert_eq!(crate::types::bot_name_of_branch("bot/"), None);
        assert_eq!(crate::types::bot_name_of_branch("robots/nightwatch"), None);
    }

    #[test]
    fn an_unlandable_resolution_round_stops_at_a_rebase_wait_and_says_what_to_do() {
        let said = vec!["the resolution round left no tree the control plane can land in /runs/t/app: the worktree has uncommitted changes; what was never committed cannot be landed. The round's commit c1 is kept as it is; what lands is a commit, so leave the worktree clean with the resolution committed (cause: rebase)\nM f.rs".to_owned()];
        let reason = unresolved_wait_reason(&said);
        assert!(reason.starts_with("the resolution round left no tree the control plane can land in /runs/t/app: the worktree has uncommitted changes; what was never committed cannot be landed."), "{reason}");
        assert!(reason.ends_with("; continue to run one more resolution round, reject to stop (cause: rebase)"), "the wait offers continue and names the cause once: {reason}");
        assert_eq!(crate::types::cause_word_of_reason(&reason), Some("rebase".to_owned()), "the first line carries the class");
        let spec = unresolved_round_spec("do the thing", &said);
        assert!(spec.starts_with("do the thing\n\nA landing's rebase conflicted, and the last resolution round left no tree the control plane can land:\n"), "{spec}");
        assert!(spec.contains("uncommitted changes") && spec.ends_with("Then run the usual verifications; the review follows.\n"), "{spec}");
        assert!(!spec.contains("cause: rebase"), "the round reads what happened, not the wait's field: {spec}");
    }

    fn rebased(repo: &str, approved: &str, tree: Option<&str>, checks_stand: bool) -> Rebased {
        Rebased { repo: repo.into(), approved: approved.into(), tree: tree.map(str::to_owned), checks_stand }
    }

    #[test]
    fn after_a_rebase_the_earned_checks_stand_only_on_a_bot_s_own_branch_and_only_where_every_rebase_says_so() {
        let bot = targets(&[("app", "bot/nightwatch")]);
        let both = targets(&[("app", "bot/nightwatch"), ("lib", "bot/nightwatch")]);
        let one = vec![rebased("app", "x0", Some("tree-of-x0"), true)];
        assert_eq!(stood_after_rebase(true, &bot, &one), Some(BTreeMap::from([("app".to_owned(), ("x0".to_owned(), "tree-of-x0".to_owned()))])), "the commit the checks were earned on and its tree are what the landing reads");
        assert_eq!(stood_after_rebase(false, &bot, &one), None, "an execution that began before the rule reruns the gate, as it recorded");
        assert_eq!(stood_after_rebase(true, &targets(&[("app", "main")]), &one), None, "the project's branch keeps the whole gate");
        assert_eq!(stood_after_rebase(true, &targets(&[("app", "bot/nightwatch"), ("lib", "main")]), &one), None, "where any repository lands on the project's branch, the gate runs for all");
        assert_eq!(stood_after_rebase(true, &bot, &[rebased("app", "x0", Some("tree-of-x0"), false)]), None, "a landing that takes other work of the bot's runs the gate");
        assert_eq!(stood_after_rebase(true, &bot, &[rebased("app", "x0", None, true)]), None, "no tree to read the checks from: the gate runs");
        assert_eq!(stood_after_rebase(true, &bot, &[]), None, "nothing rebased, nothing stands");
        let two = vec![rebased("app", "x0", Some("tree-of-x0"), true), rebased("lib", "y0", Some("tree-of-y0"), true)];
        assert_eq!(stood_after_rebase(true, &both, &two).unwrap().len(), 2, "every rebased repository stands on its own earned commit");
        assert_eq!(stood_after_rebase(true, &both, &[rebased("app", "x0", Some("tree-of-x0"), true), rebased("lib", "y0", Some("tree-of-y0"), false)]), None, "one repository that needs the gate gives every repository the gate");
    }

    #[test]
    fn the_landing_names_the_commit_the_checks_were_earned_on_only_when_it_is_not_the_commit_to_land() {
        let stood = BTreeMap::from([("app".to_owned(), ("x0".to_owned(), "tree-of-x0".to_owned()))]);
        assert_eq!(checks_earned_on(&stood, "app", "x1"), Some(&("x0".to_owned(), "tree-of-x0".to_owned())), "a rebased commit lands on the checks of the commit it was rebased from");
        assert_eq!(checks_earned_on(&stood, "app", "x0"), None, "the commit to land is the one that was checked");
        assert_eq!(checks_earned_on(&stood, "lib", "y1"), None, "another repository's earned commit is not this landing's");
        assert_eq!(earned_evidence("x0", "tree-of-x1"), "; earned on x0 before the landing's rebase and not run again on the rebased tree tree-of-x1, because the tip had moved");
    }

    #[test]
    fn a_tip_that_moves_again_before_the_landing_keeps_the_commit_the_checks_were_first_earned_on() {
        let mut stood = BTreeMap::new();
        keep_earned(&mut stood, BTreeMap::from([("app".to_owned(), ("x0".to_owned(), "tree-of-x0".to_owned()))]));
        keep_earned(&mut stood, BTreeMap::from([("app".to_owned(), ("x1".to_owned(), "tree-of-x1".to_owned())), ("lib".to_owned(), ("y0".to_owned(), "tree-of-y0".to_owned()))]));
        assert_eq!(stood, BTreeMap::from([("app".to_owned(), ("x0".to_owned(), "tree-of-x0".to_owned())), ("lib".to_owned(), ("y0".to_owned(), "tree-of-y0".to_owned()))]), "a second rebase of a repository that already stands changes nothing: the checks were earned before the first one");
        assert_eq!(checks_earned_on(&stood, "app", "x2"), Some(&("x0".to_owned(), "tree-of-x0".to_owned())));
    }
