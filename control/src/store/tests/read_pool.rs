use super::*;

fn descriptors_or_unmeasured(test: &str, path: &Path) -> Option<usize> {
    let counted = crate::descriptors_on(path);
    if counted.is_none() {
        eprintln!("unmeasured on this host: {test}: this process cannot list its own file descriptors, so the descriptors on {} are not counted", path.display());
    }
    counted
}

#[test]
fn many_parallel_reads_keep_at_most_the_cap_open_and_close_the_rest_afterwards() {
    const TEST: &str = "many_parallel_reads_keep_at_most_the_cap_open_and_close_the_rest_afterwards";
    let d = crate::test_dir("store-read-pool-cap");
    let s = Store::open(&d).unwrap();
    s.upsert_project("alpha", "/w/alpha").unwrap();
    let (stop, peak) = (Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
    let (watching, widest) = (stop.clone(), peak.clone());
    let watcher = {
        let s = s.clone();
        std::thread::spawn(move || {
            while !watching.load(Ordering::Relaxed) {
                widest.fetch_max(s.db_connections().open, Ordering::Relaxed);
                std::thread::sleep(Duration::from_micros(50));
            }
        })
    };
    let readers: Vec<_> = (0..96)
        .map(|_| {
            let s = s.clone();
            std::thread::spawn(move || {
                for _ in 0..40 {
                    let rows = s.projects().unwrap();
                    assert_eq!(rows.len(), 1);
                }
            })
        })
        .collect();
    let sampled = peak.load(Ordering::Relaxed);
    for r in readers {
        r.join().unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    watcher.join().unwrap();
    let after = s.db_connections();
    assert_eq!(after.cap, READ_POOL_MAX + 1, "the writer and the read pool's cap");
    assert!(sampled <= READ_POOL_MAX + 1 && peak.load(Ordering::Relaxed) <= READ_POOL_MAX + 1, "while 96 threads read at once the store held at most {} connections: sampled {sampled}, widest {}", READ_POOL_MAX + 1, peak.load(Ordering::Relaxed));
    assert_eq!((after.open, after.idle), (READ_POOL_IDLE + 1, READ_POOL_IDLE), "once every read is done the pool keeps only its idle readers, and the writer is the one more: {after:?}");
    assert_eq!(s.projects().unwrap().len(), 1, "the idle readers answer");
    match descriptors_or_unmeasured(TEST, &d.join("sandbar.db")) {
        Some(open) => {
            let wal = crate::descriptors_on(&d.join("sandbar.db-wal"));
            eprintln!("{TEST}: descriptors while {READ_POOL_MAX} readers are the cap: sampled peak {} open, widest {}, after the reads {:?}, on the database file {open}, on the write-ahead log {wal:?}", sampled, peak.load(Ordering::Relaxed), after);
            assert!(open <= READ_POOL_MAX + 1, "descriptors on the database file after the reads: {open}, the cap is {}; SQLite parks the descriptor of a closed reader for the next reader to reuse, so this is the high-water mark of readers open at once", READ_POOL_MAX + 1);
        }
        None => {}
    }
    match descriptors_or_unmeasured(TEST, &d.join("sandbar.db-wal")) {
        Some(open) => assert!(open <= READ_POOL_IDLE + 1, "descriptors on the write-ahead log after the reads, one per live connection: {open}"),
        None => {}
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_stalled_reader_leaves_the_rest_to_other_reads_and_a_full_pool_refuses_a_read_after_its_wait() {
    let d = crate::test_dir("store-read-pool-stall");
    let s = Store::open(&d).unwrap();
    s.set_read_wait(Duration::from_millis(400));
    s.upsert_project("alpha", "/w/alpha").unwrap();
    let mut stalled = Vec::new();
    for _ in 0..READ_POOL_MAX - 1 {
        stalled.push(s.hold_a_reader().unwrap());
    }
    assert_eq!(s.db_connections(), DbConnections { open: READ_POOL_MAX, idle: 0, waiting: 0, cap: READ_POOL_MAX + 1 }, "each stalled reader holds one connection: {:?}", s.db_connections());
    assert_eq!(s.projects().unwrap().len(), 1, "the one connection left serves the read");

    stalled.push(s.hold_a_reader().unwrap());
    let waiter = {
        let s = s.clone();
        std::thread::spawn(move || s.projects().map(|rows| rows.len()))
    };
    let until = Instant::now() + Duration::from_secs(30);
    while s.db_connections().waiting == 0 {
        assert!(Instant::now() < until, "the read never came to wait for a connection: {:?}", s.db_connections());
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(s.db_connections(), DbConnections { open: READ_POOL_MAX + 1, idle: 0, waiting: 1, cap: READ_POOL_MAX + 1 }, "the read waits at the full pool and the census shows it");
    drop(stalled.pop());
    assert_eq!(waiter.join().unwrap().unwrap(), 1, "the read that waited gets the connection the stalled reader let go, before its wait runs out");
    assert_eq!(s.db_connections(), DbConnections { open: READ_POOL_MAX + 1, idle: 1, waiting: 0, cap: READ_POOL_MAX + 1 }, "the returned connection went to the waiter and back to the idle ones");

    for _ in 0..READ_POOL_MAX - stalled.len() {
        stalled.push(s.hold_a_reader().unwrap());
    }
    assert_eq!(s.db_connections(), DbConnections { open: READ_POOL_MAX + 1, idle: 0, waiting: 0, cap: READ_POOL_MAX + 1 }, "every read connection is held");
    let t0 = Instant::now();
    let err = s.projects().unwrap_err();
    assert!(t0.elapsed() >= Duration::from_millis(400), "the read waited its whole wait first: {:?}", t0.elapsed());
    let busy = err.downcast_ref::<ReadersBusy>().unwrap_or_else(|| panic!("the error names the pool: {err:#}"));
    assert_eq!((busy.open, busy.waited), (READ_POOL_MAX, Some(Duration::from_millis(400))));
    assert!(err.to_string().contains(&format!("all {READ_POOL_MAX} read connections are checked out")), "{err}");
    assert_eq!(s.db_connections().open, READ_POOL_MAX + 1, "a refused read leaves the count where it was");

    drop(stalled);
    let after = s.db_connections();
    assert_eq!((after.open, after.idle, after.waiting), (READ_POOL_IDLE + 1, READ_POOL_IDLE, 0), "the released connections beyond the idle ones are closed: {after:?}");
    assert_eq!(s.projects().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_pool_refuses_a_read_from_a_parked_runtime_worker_at_once_and_waits_only_where_nobody_is_parked() {
    let d = crate::test_dir("store-read-pool-parked-worker");
    let s = Store::open(&d).unwrap();
    let waited = Duration::from_millis(1000);
    s.set_read_wait(waited);
    s.upsert_project("alpha", "/w/alpha").unwrap();
    let stalled: Vec<_> = (0..READ_POOL_MAX).map(|_| s.hold_a_reader().unwrap()).collect();
    assert_eq!(s.db_connections(), DbConnections { open: READ_POOL_MAX + 1, idle: 0, waiting: 0, cap: READ_POOL_MAX + 1 }, "every read connection is held: {:?}", s.db_connections());
    let (stop, widest) = (Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
    let watching = {
        let (s, stop, widest) = (s.clone(), stop.clone(), widest.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                widest.fetch_max(s.db_connections().waiting, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    };

    let api = {
        let s = s.clone();
        tokio::spawn(async move {
            let t0 = Instant::now();
            let rows = s.blocking().projects().await.map(|rows| rows.len());
            (t0.elapsed(), rows)
        })
    };
    let plain = {
        let s = s.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let rows = s.projects().map(|rows| rows.len());
            (t0.elapsed(), rows)
        })
    };
    let until = Instant::now() + Duration::from_secs(30);
    while s.db_connections().waiting < 2 {
        assert!(Instant::now() < until, "the awaited read and the plain thread's read never both came to wait for a connection: {:?}", s.db_connections());
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let turn = {
        let s = s.clone();
        tokio::spawn(async move {
            let t0 = Instant::now();
            let rows = s.blocking().run_sync(|st| st.projects().map(|rows| rows.len()));
            (t0.elapsed(), rows)
        })
    };
    let (turn_took, turn) = turn.await.unwrap();
    let (api_took, api) = api.await.unwrap();
    let (plain_took, plain) = plain.join().unwrap();
    stop.store(true, Ordering::Relaxed);
    let widest_waiting = widest.load(Ordering::Relaxed);
    watching.join().unwrap();

    assert!(turn_took < waited / 2, "the read whose worker is parked on it is refused at once while two reads wait, not after a wait of {waited:?}: {turn_took:?}");
    let turn = turn.unwrap_err();
    let busy = turn.downcast_ref::<ReadersBusy>().unwrap_or_else(|| panic!("the refusal names the pool: {turn:#}"));
    assert_eq!((busy.open, busy.waited), (READ_POOL_MAX, None), "it did not wait: {busy:?}");
    assert!(turn.to_string().contains(&format!("all {READ_POOL_MAX} read connections are checked out and this read does not wait for one")), "{turn}");

    for (took, read) in [(api_took, api), (plain_took, plain)] {
        assert!(took >= waited, "a read from a thread that may block waits its whole wait first: {took:?}");
        let busy = read.as_ref().err().and_then(|e| e.downcast_ref::<ReadersBusy>()).unwrap_or_else(|| panic!("the refusal names the pool: {read:?}"));
        assert_eq!((busy.open, busy.waited), (READ_POOL_MAX, Some(waited)), "{busy:?}");
        assert!(read.unwrap_err().to_string().contains(&format!("within {} ms", waited.as_millis())), "the refusal names the wait that ran out");
    }
    assert!(widest_waiting <= 2, "only the awaited read and the plain thread's read ever wait; the parked worker's read never does: at most {widest_waiting} waiting at once");
    assert_eq!(s.db_connections(), DbConnections { open: READ_POOL_MAX + 1, idle: 0, waiting: 0, cap: READ_POOL_MAX + 1 }, "the three refusals left the pool as it was: {:?}", s.db_connections());
    drop(stalled);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_reader_that_cannot_be_opened_gives_its_place_back() {
    let d = crate::test_dir("store-read-pool-unopenable");
    let s = Store::open(&d).unwrap();
    let gone = d.join("gone").join("sandbar.db");
    let missing = Store {
        path: gone.to_string_lossy().into_owned(),
        conn: s.conn.clone(),
        readers: Some(Arc::new(ReadPool::new(gone.to_string_lossy().into_owned(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX))),
        runtime_thread_calls: Default::default(),
        pr_track_queries: Default::default(),
    };
    let mut opened = 0;
    for _ in 0..READ_POOL_MAX {
        if missing.hold_a_reader().is_ok() {
            opened += 1;
        }
    }
    assert_eq!(opened, 0, "no reader opens on a database that is not there");
    assert_eq!(missing.db_connections(), DbConnections { open: 1, idle: 0, waiting: 0, cap: READ_POOL_MAX + 1 }, "a reader that could not open does not keep a place");
    let _ = std::fs::remove_dir_all(&d);
}
