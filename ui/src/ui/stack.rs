use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;

pub const CLI_ENV: &str = "SANDBAR_APP_CLI";

pub const DOWN_LIMIT: Duration = Duration::from_secs(120);

pub const PROBE: Duration = Duration::from_secs(2);

pub const LAST_LINES: usize = 5;

pub fn cli_from_env() -> Option<PathBuf> {
    let path = std::env::var_os(CLI_ENV).map(PathBuf::from)?;
    path.is_file().then_some(path)
}

pub fn down(cli: &Path) -> bool {
    let Ok(mut child) = Command::new(cli).arg("down").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let deadline = Instant::now() + DOWN_LIMIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {}
            Err(_) => return false,
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn stack_is_down(cli: Option<&Path>, api: &str) -> bool {
    cli.is_some() && !crate::api::Client::new(api).answers(PROBE)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    Line(String),
    Over(End),
}

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Code(i32),
    Killed,
    NotStarted(String),
}

pub fn last_lines(said: &str) -> Vec<String> {
    let mut kept: Vec<&str> = Vec::new();
    for line in said.lines().filter(|l| !l.is_empty()) {
        if kept.len() == LAST_LINES {
            kept.remove(0);
        }
        kept.push(line);
    }
    kept.into_iter().map(str::to_owned).collect()
}

#[derive(Default)]
pub struct Run {
    child: Mutex<Option<Child>>,
    stopped: AtomicBool,
}

impl Run {
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(child) = self.lock().as_mut() {
            let _ = child.kill();
        }
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Child>> {
        self.child.lock().unwrap_or_else(|p| p.into_inner())
    }
}

pub fn run_up(cli: &Path, run: Arc<Run>, said: UnboundedSender<Said>) {
    let mut child = match Command::new(cli).arg("up").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(e) => {
            let _ = said.unbounded_send(Said::Over(End::NotStarted(e.to_string())));
            return;
        }
    };
    let (out, warnings) = (child.stdout.take(), child.stderr.take());
    *run.lock() = Some(child);
    if run.stopped() {
        run.stop();
    }
    let warn_said = said.clone();
    let warnings = std::thread::spawn(move || say(warnings, &warn_said));
    say(out, &said);
    let _ = warnings.join();
    let _ = said.unbounded_send(Said::Over(wait_for(run)));
}

fn say<R: std::io::Read>(from: Option<R>, said: &UnboundedSender<Said>) {
    use std::io::BufRead;
    let Some(from) = from else { return };
    for line in std::io::BufReader::new(from).lines().map_while(Result::ok) {
        let _ = said.unbounded_send(Said::Line(line));
    }
}

fn wait_for(run: Arc<Run>) -> End {
    loop {
        let over = run.lock().as_mut().and_then(|c| c.try_wait().ok().flatten());
        if let Some(status) = over {
            return match status.code() {
                Some(code) => End::Code(code),
                None => End::Killed,
            };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
