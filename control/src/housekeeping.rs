use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) const HOUSEKEEPING_WAIT: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(100);
const CLEAN: &str = "clean";
const RUNS: &str = "runs";
const TRASH_PREFIX: &str = ".verify-trash.";

pub(crate) fn housekeeping_dir(worktree: &Path) -> PathBuf {
    worktree.join("target").join(".verify-housekeeping")
}

pub(crate) struct Housekeeping {
    dir: PathBuf,
    mine: Option<PathBuf>,
}

impl Housekeeping {
    pub(crate) fn start(worktree: &Path) -> Self {
        let dir = housekeeping_dir(worktree);
        let mine = Self::wait_while_a_cleaner_holds_the_lock(&dir).and_then(|()| std::fs::create_dir_all(dir.join(RUNS)).ok()).and_then(|()| own_marker(&dir));
        Self { dir, mine }
    }

    pub(crate) fn finish(&self, remove: &[PathBuf]) {
        let Some(mine) = &self.mine else { return };
        let _ = std::fs::remove_dir(mine);
        let Some(clean) = CleanLock::take(&self.dir) else { return };
        let trash: Vec<PathBuf> = if holders(&self.dir).is_empty() { remove.iter().filter_map(|target| move_aside(target, &self.dir)).collect() } else { Vec::new() };
        drop(clean);
        for path in trash {
            let _ = std::fs::remove_dir_all(path);
        }
    }

    fn wait_while_a_cleaner_holds_the_lock(dir: &Path) -> Option<()> {
        let began = Instant::now();
        while dir.join(CLEAN).exists() && began.elapsed() < HOUSEKEEPING_WAIT {
            std::thread::sleep(TICK);
        }
        Some(())
    }
}

struct CleanLock(PathBuf);

impl CleanLock {
    fn take(dir: &Path) -> Option<Self> {
        let mut began = Instant::now();
        let mut steals = 0;
        loop {
            match std::fs::create_dir(dir.join(CLEAN)) {
                Ok(()) => return Some(CleanLock(dir.join(CLEAN))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return None,
            }
            if began.elapsed() < HOUSEKEEPING_WAIT {
                std::thread::sleep(TICK);
                continue;
            }
            steals += 1;
            if steals > 2 {
                return None;
            }
            let _ = std::fs::remove_dir(dir.join(CLEAN));
            began = Instant::now();
        }
    }
}

impl Drop for CleanLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

pub(crate) fn holders(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir.join(RUNS)) else { return Vec::new() };
    read.flatten().map(|e| e.path()).collect()
}

fn stamp() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default()
}

fn own_marker(dir: &Path) -> Option<PathBuf> {
    let stamp = stamp();
    for n in 0..100 {
        let mine = dir.join(RUNS).join(format!("run.{}.{stamp}.{n}", std::process::id()));
        match std::fs::create_dir(&mine) {
            Ok(()) => return Some(mine),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

fn move_aside(target: &Path, dir: &Path) -> Option<PathBuf> {
    if !target.exists() {
        return None;
    }
    let trash = dir.parent()?.join(format!("{TRASH_PREFIX}{}.{}", std::process::id(), stamp()));
    std::fs::create_dir(&trash).ok()?;
    if std::fs::rename(target, trash.join(target.file_name().unwrap_or_default())).is_err() {
        let _ = std::fs::remove_dir_all(target);
        return None;
    }
    Some(trash)
}

#[cfg(test)]
mod tests;
