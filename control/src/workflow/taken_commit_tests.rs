    use super::*;

    fn out(outcome: &str, old_commit: &str, new_commit: Option<&str>, onto: &str, conflicts: &[&str], reason: Option<&str>, round_commit: Option<&str>, worktree_commit: Option<&str>) -> RebaseOut {
        RebaseOut {
            outcome: outcome.to_owned(),
            repo: "app".to_owned(),
            branch: "bot/nightwatch".to_owned(),
            old_commit: old_commit.to_owned(),
            new_commit: new_commit.map(str::to_owned),
            onto: onto.to_owned(),
            tree: new_commit.map(|c| format!("tree-of-{c}")),
            conflicts: conflicts.iter().map(|c| c.to_string()).collect(),
            reason: reason.map(str::to_owned),
            round_commit: round_commit.map(str::to_owned),
            worktree_commit: worktree_commit.map(str::to_owned),
            activity_id: 9, checks_stand: false,
        }
    }

    fn repo() -> RepoTarget {
        RepoTarget { id: "app".into(), branch: "main".into(), mode: "fast-forward".into(), base_commit: "task-base".into(), worktree: "/tmp/app".into() }
    }

    #[test]
    fn a_conflict_on_the_taken_worktree_commit_starts_the_resolution_round_at_that_commit() {
        let (round, fix, tip) = ("r0und", "f1x", "t1p");
        let mut changed = BTreeMap::from([("app".to_owned(), round.to_owned())]);
        let mut trees = BTreeMap::new();
        let r = out("conflict", fix, None, tip, &["doctor.rs"], Some("rebase conflict on bot/nightwatch (onto t1p): doctor.rs; the worktree was restored to the approved commit f1x"), Some(round), Some(fix));
        assert_eq!(
            note_rebase("app", r, &mut changed, &mut trees),
            RebaseNote::Conflict { why: "rebase conflict on bot/nightwatch (onto t1p): doctor.rs; the worktree was restored to the approved commit f1x".to_owned(), files: vec!["doctor.rs".to_owned()], tip: tip.to_owned(), branch: "bot/nightwatch".to_owned() },
            "the conflict is the activity's own words, its files and its tip, as before"
        );
        assert_eq!(changed, BTreeMap::from([("app".to_owned(), fix.to_owned())]), "the worktree's commit, not the round's, is what the task now holds for the repository");
        assert!(trees.is_empty(), "nothing is handed to the verification: the round resolves first");
        let next = round_repo(&repo(), &changed);
        assert_eq!((next.id.as_str(), next.base_commit.as_str(), next.worktree.as_str()), ("app", fix, "/tmp/app"), "the resolution round is told to start where the rebase left the worktree: the runtime finds HEAD there and checks nothing out over it");
        assert_ne!(next.base_commit, round, "the round's commit, checked out over the worktree, is what dropped the bot's fix");
    }

    #[test]
    fn a_person_s_conflict_keeps_the_approved_commit_as_the_round_s_start() {
        let mut changed = BTreeMap::from([("app".to_owned(), "appr0ved".to_owned())]);
        let mut trees = BTreeMap::new();
        let r = out("conflict", "appr0ved", None, "t1p", &["f.rs"], Some("rebase conflict on main (onto t1p): f.rs; the worktree was restored to the approved commit appr0ved"), None, None);
        assert!(matches!(note_rebase("app", r, &mut changed, &mut trees), RebaseNote::Conflict { .. }), "a person's task names no bot's commits and conflicts as before");
        assert_eq!(changed, BTreeMap::from([("app".to_owned(), "appr0ved".to_owned())]), "the approved commit is the restored one: nothing moves");
        assert_eq!(round_repo(&repo(), &changed).base_commit, "appr0ved");
    }

    #[test]
    fn a_rebased_worktree_hands_over_its_new_commit_and_tree_and_an_up_to_date_one_nothing() {
        let mut changed = BTreeMap::from([("app".to_owned(), "r0und".to_owned())]);
        let mut trees = BTreeMap::from([("app".to_owned(), "tree-of-r0und".to_owned())]);
        let r = out("rebased", "r0und", Some("reb4sed"), "t1p", &[], Some("bot/nightwatch had moved to t1p: rebased r0und onto it as reb4sed"), Some("r0und"), Some("reb4sed"));
        assert_eq!(note_rebase("app", r, &mut changed, &mut trees), RebaseNote::Rebased { onto: "t1p".to_owned() });
        assert_eq!((changed["app"].as_str(), trees["app"].as_str()), ("reb4sed", "tree-of-reb4sed"), "the rebased commit and its tree are what is verified and landed");
        let r = out("up-to-date", "reb4sed", None, "t1p", &[], None, Some("reb4sed"), Some("reb4sed"));
        assert_eq!(note_rebase("app", r, &mut changed, &mut trees), RebaseNote::Unchanged);
        assert_eq!((changed["app"].as_str(), trees["app"].as_str()), ("reb4sed", "tree-of-reb4sed"), "already on the line: nothing moves");
        let r = out("unresolved", "reb4sed", None, "t1p", &[], Some("the resolution round left no tree the control plane can land in /tmp/app: the worktree has uncommitted changes"), Some("reb4sed"), Some("reb4sed"));
        assert_eq!(note_rebase("app", r, &mut changed, &mut trees), RebaseNote::Unresolved("the resolution round left no tree the control plane can land in /tmp/app: the worktree has uncommitted changes".to_owned()));
        assert_eq!(changed["app"], "reb4sed", "an unresolved round moves nothing");
    }
