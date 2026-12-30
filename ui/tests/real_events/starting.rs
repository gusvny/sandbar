fn a_stack_cli(name: &str, up: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::temp_dir().join(format!("sandbar-ui-start-{name}-{}", std::process::id()));
    std::fs::write(&path, format!("#!/bin/sh\ncase \"$1\" in\n    up) {up} ;;\n    down) exit 0 ;;\nesac\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

const A_LOADED_HOST: std::time::Duration = std::time::Duration::from_secs(60);

const THE_REST_OF_UP: std::time::Duration = std::time::Duration::from_secs(3);

const A_LOADED_WAKE: std::time::Duration = std::time::Duration::from_millis(1500);

fn a_signal_reaches_another_process() -> bool {
    let mut sleeper = std::process::Command::new("sleep").arg("3").spawn().unwrap();
    let allowed = sleeper.kill().is_ok();
    if allowed {
        let _ = sleeper.wait();
    }
    allowed
}

fn wait_for(h: &mut Harness, until: impl Fn(&mut Harness) -> bool) -> bool {
    let began = std::time::Instant::now();
    loop {
        h.pump();
        if until(h) {
            return true;
        }
        if began.elapsed() > A_LOADED_HOST {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn failed_screen(h: &mut Harness) -> bool {
    h.read(|s| s.starting.as_ref().is_some_and(|s| s.failed.is_some()))
}

#[gpui::test]
fn the_starting_screen_shows_what_up_says_and_gives_way_to_the_shell_once_the_control_plane_answers(cx: &mut TestAppContext) {
    let fake = sandbar_ui_core::fixtures::Fake::start();
    fake.set_api_down(true);
    let cli = a_stack_cli("comes-up", "printf 'gateway    started          pid 1  proxy http://127.0.0.1:1\\n'; printf '[up] the disk is low\\n' >&2; printf 'temporal    started          pid 2\\n'; printf 'serve      started          pid 3\\n'; exit 0");
    let mut h = Harness::open_starting(cx, "start-comes-up", W, H, fake.clone(), cli.clone());
    assert!(wait_for(&mut h, |h| h.read(|s| s.starting.as_ref().is_some_and(|s| s.said.len() == 4))), "up's lines reach the window: {}", h.text_snapshot());
    assert!(h.has_text(strings::t("start.title")), "the window opens on the starting screen: {}", h.text_snapshot());
    let said = h.texts_within("start-screen");
    let lines: Vec<&str> = said.iter().map(String::as_str).collect();
    let services: Vec<&str> = lines.iter().copied().filter(|l| !l.starts_with("[up]") && *l != strings::t("start.title")).collect();
    assert_eq!(services, ["gateway started pid 1 proxy http://127.0.0.1:1", "temporal started pid 2", "serve started pid 3"], "the services come up one line at a time, as up prints them: {said:?}");
    assert!(lines.contains(&"[up] the disk is low"), "a warning up prints on stderr is on the screen too: {said:?}");
    assert!(!h.has_text("Sort the rail"), "the shell's rows are not on screen: the first load waits for the control plane: {}", h.text_snapshot());
    assert!(h.read(|s| !s.state.started && s.starting.as_ref().is_some_and(|s| !s.answered)), "nothing was asked of a control plane that is not up");
    assert!(h.quit_log().is_empty(), "starting stops nothing");

    h.fake.set_api_down(false);
    let began = std::time::Instant::now();
    while h.read(|s| s.starting.is_some()) && began.elapsed() < A_LOADED_HOST {
        h.advance(300);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(h.read(|s| s.starting.is_none()), "the starting screen is gone once the control plane answers and up exited 0");
    assert!(h.read(|s| s.state.started && !s.state.projects.is_empty()), "the shell took its place with its state loaded: no blank frame between");
    assert!(!h.has_text(strings::t("start.title")) && h.has_text("Sort the rail"), "the normal shell is on screen: {}", h.text_snapshot());
    assert_eq!(h.read(|s| s.stack.clone()), Some(cli), "the window still owns the stack it started");
    assert!(h.quit_log().is_empty(), "nothing stopped on the way");
}

#[gpui::test]
fn a_failed_up_shows_its_last_lines_with_retry_and_quit_and_a_retry_runs_up_again(cx: &mut TestAppContext) {
    let fake = sandbar_ui_core::fixtures::Fake::start();
    fake.set_api_down(true);
    let runs = std::env::temp_dir().join(format!("sandbar-ui-start-runs-{}", std::process::id()));
    let _ = std::fs::remove_file(&runs);
    let cli = a_stack_cli("fails", &format!("printf 'ran\\n' >> '{}'; printf 'gateway    started\\n'; printf 'serve: port 8790 is still held by pid 4242\\n'; printf 'low disk\\n'; printf 'x\\n'; printf 'y\\n'; printf 'z\\n'; exit 3", runs.display()));
    let mut h = Harness::open_starting(cx, "start-fails", W, H, fake, cli.clone());
    assert!(wait_for(&mut h, failed_screen), "the failure reaches the window: {}", h.text_snapshot());
    let inside = h.texts_within("start-screen");
    assert_eq!(inside[0], strings::tf("start.failed", &[("code", "3")]), "the screen names the exit, in the window, no system dialog: {inside:?}");
    assert_eq!(inside[1..6], ["serve: port 8790 is still held by pid 4242", "low disk", "x", "y", "z"], "the last lines of what up said, oldest first: {inside:?}");
    assert_eq!(inside[6..], [strings::t("start.retry"), strings::t("quit.confirm")], "Retry and Quit are the two ways on: {inside:?}");
    assert!(!h.has_text("gateway started"), "only the last lines are shown: {}", h.text_snapshot());
    assert!(h.quit_log().is_empty(), "a failed up stops nothing: the window waits for the person");

    h.click("start-retry");
    assert!(wait_for(&mut h, |h| std::fs::read_to_string(&runs).map(|r| r == "ran\nran\n").unwrap_or(false) && failed_screen(h)), "Retry runs up again, and its failure is shown the same way: {}", h.text_snapshot());
    assert_eq!(h.texts_within("start-screen")[0], strings::tf("start.failed", &[("code", "3")]));
    assert!(h.quit_log().is_empty());

    h.click("start-quit");
    assert_eq!(h.quit_log(), vec![format!("down {}", cli.display()), "quit".to_owned()], "Quit goes the quit path, which stops the stack");
}

#[gpui::test]
fn quitting_while_the_stack_starts_stops_the_run_and_what_it_started(cx: &mut TestAppContext) {
    let kills = a_signal_reaches_another_process();
    let fake = sandbar_ui_core::fixtures::Fake::start();
    fake.set_api_down(true);
    let done = std::env::temp_dir().join(format!("sandbar-ui-start-done-{}", std::process::id()));
    let _ = std::fs::remove_file(&done);
    let cli = a_stack_cli("slow", &format!("printf 'gateway    started\\n'; sleep {} >/dev/null 2>&1; printf 'serve      started\\n'; printf 'up\\n' > '{}'; exit 3", THE_REST_OF_UP.as_secs(), done.display()));
    let mut h = Harness::open_starting(cx, "start-quit", W, H, fake, cli.clone());
    assert!(wait_for(&mut h, |h| h.has_text("gateway started")), "the run is going: {}", h.text_snapshot());
    assert!(h.read(|s| s.starting.as_ref().is_some_and(|s| !s.run.stopped() && s.failed.is_none())));
    assert!(!done.exists(), "the quit comes while the run is still going");

    h.dispatch_app_action(QuitApp);
    assert_eq!(h.quit_log(), vec![format!("down {}", cli.display()), "quit".to_owned()], "the quit path stops the run, then the stack, then goes");
    assert!(h.read(|s| s.starting.as_ref().is_some_and(|s| s.run.stopped())), "the run is stopped: whatever the rest of its up may print changes nothing");
    let until = std::time::Instant::now() + (if kills { THE_REST_OF_UP + A_LOADED_WAKE } else { A_LOADED_HOST });
    while !done.exists() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if kills {
        assert!(!done.exists(), "the kill ended the run: its up never got as far as its last line");
    } else {
        assert!(done.exists(), "where a sandbox refuses the kill, the run ends on its own");
    }
    h.pump();
    h.pump();
    assert!(h.read(|s| s.starting.as_ref().is_some_and(|s| s.failed.is_none() && !s.answered)), "what the stopped run said after the quit is not a failure to show, and nothing is loaded");
    assert_eq!(h.quit_log().len(), 2, "one quit, one down");
}

#[gpui::test]
fn a_launch_whose_probe_hears_the_control_plane_opens_the_window_normally(cx: &mut TestAppContext) {
    let fake = sandbar_ui_core::fixtures::Fake::start();
    let cli = a_stack_cli("answers", "exit 0");
    let api = fake.api();
    assert!(!sandbar_ui::ui::stack::stack_is_down(Some(&cli), &api), "a stack that answers opens the window normally");
    assert!(!sandbar_ui::ui::stack::stack_is_down(None, &api), "a window that owns no stack opens normally whatever answers");
    fake.set_api_down(true);
    assert!(sandbar_ui::ui::stack::stack_is_down(Some(&cli), &api), "a stack that is down opens the starting screen");
    assert!(!sandbar_ui::ui::stack::stack_is_down(None, &api), "…and a window that owns no stack still opens normally: it starts nothing");

    let mut h = Harness::open(cx, "start-answers", W, H);
    assert!(h.read(|s| s.starting.is_none() && s.stack.is_none()), "a bare launch starts nothing");
    assert!(!h.has_text(strings::t("start.title")) && h.has_text("Sort the rail"), "the shell is on screen from the first frame: {}", h.text_snapshot());
    h.dispatch_app_action(QuitApp);
    assert_eq!(h.quit_log(), vec!["quit".to_owned()], "and stops nothing on the way out");
}
