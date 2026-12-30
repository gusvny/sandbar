
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::io::AsRawFd as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use tokio_util::sync::CancellationToken;

use super::host_command::{Stopped, kill_process_group, now_text};
use super::{HostSuite, Report};

pub const EARLIER_ATTEMPT_WAIT: Duration = Duration::from_secs(180);

pub const LEFTOVER_GRACE: Duration = Duration::from_secs(30);

const POLL: Duration = Duration::from_millis(250);

pub(crate) struct Held(File);

impl Drop for Held {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

pub(crate) fn tree_an_earlier_attempt_wrote_under(suite: &HostSuite, worktree: &Path) -> PathBuf {
    suite.build_dir.and_then(|dir| worktree.join(dir).parent().map(Path::to_path_buf)).unwrap_or_else(|| worktree.to_path_buf())
}

fn lock_path(suite: &HostSuite, worktree: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut key = std::collections::hash_map::DefaultHasher::new();
    worktree.hash(&mut key);
    std::env::temp_dir().join(format!("sandbar-host-suite-{}-{:016x}.lock", suite.suite, key.finish()))
}

pub(crate) fn hold_the_build_dir(suite: &HostSuite, worktree: &Path, budget: Duration, stop: &CancellationToken) -> anyhow::Result<Option<Held>> {
    let path = lock_path(suite, worktree);
    let file = OpenOptions::new().create(true).read(true).write(true).truncate(false).mode(0o644).open(&path).with_context(|| format!("cannot open {}", path.display()))?;
    let began = Instant::now();
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(Held(file)));
        }
        if io::Error::last_os_error().raw_os_error() != Some(libc::EWOULDBLOCK) {
            return Err(anyhow::anyhow!("cannot lock {}: {}", path.display(), io::Error::last_os_error()));
        }
        if stop.is_cancelled() || began.elapsed() >= budget {
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Reaped {
    pub waited_s: f64,
    pub ended: Vec<String>,
    pub stopped: Vec<String>,
    pub left: Vec<String>,
    pub cleaned: bool,
}

impl Reaped {
    fn sentence(&self) -> String {
        if !self.cleaned && self.stopped.is_empty() && self.left.is_empty() && (self.ended.is_empty() || self.waited_s < 1.0) {
            return String::new();
        }
        let mut parts: Vec<String> = Vec::new();
        if self.cleaned {
            parts.push("removed the build dir it left".to_owned());
        }
        if !self.ended.is_empty() {
            parts.push(format!("waited for {} process(es) under the suite's tree that no live turn started to end on their own: {}", self.ended.len(), self.ended.join(" | ")));
        }
        if !self.stopped.is_empty() {
            parts.push(format!("stopped {} process(es) under the suite's tree that no live turn started: {}", self.stopped.len(), self.stopped.join(" | ")));
        }
        if !self.left.is_empty() {
            parts.push(format!("could not stop {} process(es) under the suite's tree that no live turn started: {}", self.left.len(), self.left.join(" | ")));
        }
        format!("Before this run, {} ({} s).\n", parts.join("; and "), self.waited_s)
    }
}

pub(crate) fn reap_what_an_earlier_attempt_left(tree: &Path, grace: Duration, stop: &CancellationToken) -> Reaped {
    let began = Instant::now();
    let names = |left: &[sandbar_agent::sweep::Process]| left.iter().map(|p| p.command.clone()).collect::<Vec<String>>();
    let mut left = sandbar_agent::sweep::leftovers_under(tree);
    let first = names(&left);
    loop {
        if left.is_empty() {
            return Reaped { waited_s: secs(began.elapsed()), ended: first, ..Default::default() };
        }
        let waited = began.elapsed();
        if waited >= grace || stop.is_cancelled() {
            for process in &left {
                kill_process_group(process.pid);
            }
            let deadline = Instant::now() + sandbar_agent::sweep::SWEEP_GRACE;
            while Instant::now() < deadline && !sandbar_agent::sweep::leftovers_under(tree).is_empty() {
                std::thread::sleep(Duration::from_millis(50));
            }
            let still = names(&sandbar_agent::sweep::leftovers_under(tree));
            return Reaped { waited_s: secs(waited), ended: Vec::new(), stopped: names(&left).into_iter().filter(|command| !still.contains(command)).collect(), left: still, ..Default::default() };
        }
        std::thread::sleep(POLL);
        left = sandbar_agent::sweep::leftovers_under(tree);
    }
}

pub(crate) fn clean_the_build_dir_an_earlier_attempt_left(suite: &HostSuite, worktree: &Path, reaped: &mut Reaped) {
    let Some(dir) = suite.build_dir else { return };
    if reaped.ended.is_empty() && reaped.stopped.is_empty() && reaped.left.is_empty() {
        return;
    }
    reaped.cleaned = std::fs::remove_dir_all(worktree.join(dir)).is_ok();
}

pub(crate) fn secs(how_long: Duration) -> f64 {
    (how_long.as_secs_f64() * 10.0).round() / 10.0
}

pub(crate) fn not_run_without_the_build_dir(suite: &HostSuite, why: String, began: &Instant) -> Report {
    let stopped = Stopped::new(suite.command, why.clone(), 0, now_text(), began.elapsed(), None, String::new(), String::new());
    Report::stopped(format!("{}: not run: {why}. Run the item again.", suite.tool), stopped)
}

pub(crate) fn noting_what_it_reaped(report: Report, reaped: &Reaped) -> Report {
    let sentence = reaped.sentence();
    if sentence.is_empty() {
        return report;
    }
    let mut report = report;
    match (report.note.take(), report.error.take()) {
        (Some(note), error) => {
            report.note = Some(format!("{note}\n{sentence}"));
            report.error = error;
        }
        (None, Some(error)) => report.error = Some(format!("{error}\n{sentence}")),
        (None, None) => report.note = Some(sentence),
    }
    report
}

#[cfg(test)]
mod tests;
