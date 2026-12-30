    use super::*;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static FAKE_CLOCK_NS: AtomicU64 = AtomicU64::new(0);

    fn fake_now() -> Instant {
        static BASE: OnceLock<Instant> = OnceLock::new();
        *BASE.get_or_init(Instant::now) + Duration::from_nanos(FAKE_CLOCK_NS.load(Ordering::SeqCst))
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        crate::project::git(dir, args).unwrap()
    }

    fn scratch_repo_dirty_at_landing() -> (PathBuf, String) {
        let d = crate::test_dir("land-attempt-timing");
        std::fs::create_dir_all(&d).unwrap();
        git(&d, &["init", "-q", "-b", "main"]);
        std::fs::write(d.join("calc.py"), "def div(a, b):\n    return a // b\n").unwrap();
        git(&d, &["add", "-A"]);
        git(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "base"]);
        git(&d, &["checkout", "-q", "--detach"]);
        std::fs::write(d.join("calc.py"), "def div(a, b):\n    return a / b\n").unwrap();
        git(&d, &["add", "-A"]);
        git(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "M2: exact quotient"]);
        let commit = git(&d, &["rev-parse", "HEAD"]);
        std::fs::write(d.join("landing-blocker.txt"), "a stray file keeps the worktree dirty at landing time\n").unwrap();
        (d, commit)
    }

    #[test]
    fn two_refused_land_attempts_each_record_their_own_elapsed_time() {
        let (d, commit) = scratch_repo_dirty_at_landing();
        let store = Store::open(&d.join("home")).unwrap();
        let c = Ctx {
            store: store.clone(),
            events: EventLog::new(),
            gateway: Gateway::new("http://127.0.0.1:1"),
            gateway_proxy: String::new(),
            data_dir: d.clone(),
        };
        let summary = BTreeMap::from([
            ("What".to_owned(), "M2: exact quotient".to_owned()),
            ("Why".to_owned(), "two refusals in a row".to_owned()),
        ]);
        let task = "261202-m2-timing";
        let attempts = [(Duration::from_secs(100), Duration::from_secs(107)), (Duration::from_secs(107), Duration::from_secs(109))];
        for (opens_at, finishes_at) in attempts {
            FAKE_CLOCK_NS.store(opens_at.as_nanos() as u64, Ordering::SeqCst);
            let clock = LandAttemptClock::start_on(&store, task, Some(1), fake_now).expect("open this attempt's row");
            let problem = unverified::land_commit(&d, "main", &commit, task, &summary).expect_err("the dirty worktree refuses the landing");
            let reason = problem.reason();
            assert!(reason.contains("not clean"), "the refusal is the M2 one: {reason}");
            FAKE_CLOCK_NS.store(finishes_at.as_nanos() as u64, Ordering::SeqCst);
            finish_land(&c, &clock, "error", Some(&reason), task, json!({"kind": "land", "status": "error", "error": reason})).unwrap();
        }

        let rows = store.activities_of(task).unwrap();
        let lands: Vec<_> = rows.iter().filter(|r| r.kind == "land").collect();
        assert_eq!(lands.len(), 2, "two attempts, two rows");
        assert_ne!(lands[0].id, lands[1].id, "each attempt has its own row");
        assert_eq!(lands.iter().map(|r| r.attempt).collect::<Vec<_>>(), vec![Some(1), Some(2)]);
        let elapsed: Vec<f64> = lands.iter().map(|r| r.elapsed_s.expect("the row was finished")).collect();
        let own: Vec<f64> = attempts.iter().map(|(opens_at, finishes_at)| (*finishes_at - *opens_at).as_secs_f64()).collect();
        assert_eq!(elapsed, own, "each row carries its own attempt's elapsed, not a sum: {elapsed:?}");
        for row in lands {
            assert_eq!(row.status.as_deref(), Some("error"));
            assert!(row.reason.as_deref().is_some_and(|r| r.contains("not clean")), "each row keeps its own refusal");
        }
        let _ = std::fs::remove_dir_all(d);
    }
