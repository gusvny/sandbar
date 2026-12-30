    use super::*;

    #[derive(Clone, Default)]
    struct Beats(Arc<std::sync::Mutex<Vec<Instant>>>);

    impl Beats {
        fn at(&self) -> Vec<Instant> {
            self.0.lock().unwrap().clone()
        }
    }

    fn green_report() -> crate::builtin::Report {
        crate::builtin::Report::from_findings(Vec::new())
    }

    fn slow_tool(how_long: Duration) -> tokio::task::JoinHandle<crate::builtin::Report> {
        tokio::task::spawn_blocking(move || {
            std::thread::sleep(how_long);
            green_report()
        })
    }

    fn one_beat_per_interval(at: &[Instant], every: Duration) -> Result<(), String> {
        let least = every / 2;
        match at.windows(2).find(|w| w[1] - w[0] < least) {
            Some(w) => Err(format!("one beat per interval, none bunched: two beats {:?} apart in {at:?}", w[1] - w[0])),
            None => Ok(()),
        }
    }

    #[test]
    fn a_bunched_schedule_is_not_one_beat_per_interval() {
        let every = Duration::from_millis(80);
        let t = Instant::now();
        let bunched = [t, t + Duration::from_micros(20), t + every, t + 2 * every];
        assert!(one_beat_per_interval(&bunched, every).is_err(), "two beats microseconds apart are bunched: {bunched:?}");
        let early = [t, t + every / 2 - Duration::from_millis(1)];
        assert!(one_beat_per_interval(&early, every).is_err(), "a beat inside the first half of the interval is bunched: {early:?}");
        let spaced = [t, t + every, t + 2 * every, t + 3 * every];
        assert!(one_beat_per_interval(&spaced, every).is_ok(), "one beat at every interval is not bunched: {spaced:?}");
    }

    #[tokio::test]
    async fn a_slow_builtin_keeps_its_activity_alive_with_a_beat_every_interval() {
        let every = Duration::from_millis(80);
        let beats = Beats::default();
        let seen = beats.clone();
        let started = Instant::now();
        let report = Acts::wait_for_builtin("builtin.ui-events", slow_tool(10 * every), CancellationToken::new(), every, || {
            let seen = seen.clone();
            async move {
                seen.0.lock().unwrap().push(Instant::now());
            }
        }, std::future::pending::<()>())
        .await
        .unwrap();
        assert_eq!(report.verdict, "green", "the tool's own report is the answer: {report:?}");
        let at = beats.at();
        assert!(at.len() >= 7, "a beat went out through every interval of the {} ms the tool ran: {} beats", started.elapsed().as_millis(), at.len());
        assert!(at[0].duration_since(started) < every, "the first beat goes out at once, not one interval in: {:?}", at[0].duration_since(started));
        if let Err(e) = one_beat_per_interval(&at, every) {
            panic!("{e}");
        }
    }

    #[tokio::test]
    async fn a_quick_builtin_hands_its_report_on_without_waiting_for_a_beat() {
        let beats = Beats::default();
        let seen = beats.clone();
        let running = tokio::task::spawn_blocking(|| crate::builtin::Report::cannot_run("builtin.no-secrets: nothing to read"));
        let started = Instant::now();
        let report = Acts::wait_for_builtin("builtin.no-secrets", running, CancellationToken::new(), Duration::from_secs(3600), || {
            let seen = seen.clone();
            async move {
                seen.0.lock().unwrap().push(Instant::now());
            }
        }, std::future::pending::<()>())
        .await
        .unwrap();
        assert_eq!((report.verdict.as_str(), report.error.as_deref()), ("red", Some("builtin.no-secrets: nothing to read")), "{report:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "the wait ends with the tool, not with the interval: {:?}", started.elapsed());
        assert!(beats.at().len() <= 1, "only the beat at the start was due: {:?}", beats.at().len());
    }

    #[tokio::test]
    async fn a_cancelled_activity_tells_the_builtin_to_stop_and_says_so() {
        let every = Duration::from_millis(20);
        let stop = CancellationToken::new();
        let tool_stop = stop.clone();
        let told = Arc::new(std::sync::Mutex::new(false));
        let seen_stop = told.clone();
        let running = tokio::task::spawn_blocking(move || {
            while !tool_stop.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            *seen_stop.lock().unwrap() = true;
            green_report()
        });
        let beats = Beats::default();
        let seen = beats.clone();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let waiting = tokio::spawn(async move {
            Acts::wait_for_builtin("builtin.ui-events", running, stop, every, || {
                let seen = seen.clone();
                async move {
                    seen.0.lock().unwrap().push(Instant::now());
                }
            }, async {
                let _ = rx.await;
            })
            .await
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while beats.at().len() < 2 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(beats.at().len() >= 2, "the tool ran under a beat every interval before the cancellation");
        tx.send(()).unwrap();
        let err = waiting.await.unwrap().unwrap_err().to_string();
        assert!(err.contains("cancelled or timed out while the built-in tool builtin.ui-events ran"), "{err}");
        assert!(*told.lock().unwrap(), "the tool was told to stop before the wait ended");
        let stopped = beats.at().len();
        tokio::time::sleep(5 * every).await;
        assert_eq!(beats.at().len(), stopped, "no beat goes out once the wait ended");
    }

    #[tokio::test]
    async fn a_builtin_that_panics_is_a_report_that_could_not_run() {
        let running = tokio::task::spawn_blocking(|| -> crate::builtin::Report { panic!("the tool broke") });
        let report = Acts::wait_for_builtin("builtin.no-secrets", running, CancellationToken::new(), Duration::from_secs(3600), || std::future::ready(()), std::future::pending())
            .await
            .unwrap();
        assert_eq!(report.verdict, "red", "{report:?}");
        let error = report.error.as_deref().unwrap_or_default();
        assert!(error.starts_with("builtin.no-secrets: the built-in tool could not run: task ") && error.contains("panicked with message \"the tool broke\""), "{error}");
    }
