use std::collections::HashMap;
use std::ffi::OsString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const CHECKOUT_QUIET_FOR: Duration = Duration::from_secs(30);
const WORKTREE_QUIET_FOR: Duration = Duration::from_secs(5 * 60);
const ENTRIES_AT_MOST: usize = 4096;
const STAMP_ENTRIES_AT_MOST: usize = 512;
const STAMP_METADATA_BUDGET: usize = 4096;
const KEPT_BYTES_AT_MOST: usize = 64 * 1024 * 1024;
const KEPT_FOR: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Scope {
    Checkout,
    Worktree,
    Refs,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Shape {
    Text,
    Raw,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    dir: PathBuf,
    args: Vec<String>,
    scope: Scope,
    shape: Shape,
}

struct Entry {
    stamp: u64,
    quiet: bool,
    read_at: Instant,
    out: Arc<str>,
    #[cfg(test)]
    runs: usize,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    bytes: usize,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

pub(crate) fn refs_text(dir: &Path, args: &[&str], run: impl FnOnce() -> anyhow::Result<String>) -> anyhow::Result<String> {
    read(Scope::Refs, Shape::Text, dir, args, None, Instant::now(), run)
}

pub(crate) fn refs_raw(dir: &Path, args: &[&str], run: impl FnOnce() -> anyhow::Result<String>) -> anyhow::Result<String> {
    read(Scope::Refs, Shape::Raw, dir, args, None, Instant::now(), run)
}

pub(crate) fn checkout_text(dir: &Path, args: &[&str], busy: bool, run: impl FnOnce() -> anyhow::Result<String>) -> anyhow::Result<String> {
    read(Scope::Checkout, Shape::Text, dir, args, Some(!busy), Instant::now(), run)
}

pub(crate) fn worktree_text(dir: &Path, args: &[&str], busy: bool, run: impl FnOnce() -> anyhow::Result<String>) -> anyhow::Result<String> {
    read(Scope::Worktree, Shape::Text, dir, args, Some(!busy), Instant::now(), run)
}

pub(crate) fn worktree_raw(dir: &Path, args: &[&str], busy: bool, run: impl FnOnce() -> anyhow::Result<String>) -> anyhow::Result<String> {
    read(Scope::Worktree, Shape::Raw, dir, args, Some(!busy), Instant::now(), run)
}

fn read(scope: Scope, shape: Shape, dir: &Path, args: &[&str], quiet: Option<bool>, now: Instant, run: impl FnOnce() -> anyhow::Result<String>) -> anyhow::Result<String> {
    let stamp = stamp_of(dir);
    let key = Key { dir: same_dir(dir), args: args.iter().map(|a| a.to_string()).collect(), scope, shape };
    if let Some(out) = kept_answer(&key, stamp, quiet, now) {
        return Ok(out.to_string());
    }
    let out = run();
    if let Ok(text) = &out {
        keep(key, stamp, quiet.unwrap_or(false), now, text);
    }
    out
}

fn same_dir(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

fn kept_answer(key: &Key, stamp: u64, quiet: Option<bool>, now: Instant) -> Option<Arc<str>> {
    let cache = cache().lock().ok()?;
    let entry = cache.entries.get(key)?;
    if entry.stamp != stamp {
        return None;
    }
    let quiet_for = match key.scope {
        Scope::Refs => return Some(entry.out.clone()),
        Scope::Checkout => CHECKOUT_QUIET_FOR,
        Scope::Worktree => WORKTREE_QUIET_FOR,
    };
    (quiet == Some(true) && entry.quiet && now.duration_since(entry.read_at) <= quiet_for).then(|| entry.out.clone())
}

fn keep(key: Key, stamp: u64, quiet: bool, now: Instant, text: &str) {
    let Ok(mut cache) = cache().lock() else { return };
    #[cfg(test)]
    let runs = cache.entries.get(&key).map_or(1, |entry| entry.runs + 1);
    let text: Arc<str> = Arc::from(text);
    cache.bytes += text.len();
    if let Some(prior) = cache.entries.insert(key, Entry { stamp, quiet, read_at: now, out: text, #[cfg(test)] runs }) {
        cache.bytes -= prior.out.len();
    }
    if cache.entries.len() <= ENTRIES_AT_MOST && cache.bytes <= KEPT_BYTES_AT_MOST {
        return;
    }
    cache.entries.retain(|_, entry| now.duration_since(entry.read_at) < KEPT_FOR);
    cache.bytes = cache.entries.values().map(|entry| entry.out.len()).sum();
    let mut oldest: Vec<(Instant, Key)> = cache.entries.iter().map(|(key, entry)| (entry.read_at, key.clone())).collect();
    oldest.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, key) in oldest {
        if cache.entries.len() <= ENTRIES_AT_MOST / 2 && cache.bytes <= KEPT_BYTES_AT_MOST / 2 {
            break;
        }
        if let Some(gone) = cache.entries.remove(&key) {
            cache.bytes -= gone.out.len();
        }
    }
}

#[cfg(test)]
pub(crate) fn git_runs_in(dir: &Path) -> usize {
    let dir = same_dir(dir);
    let Ok(cache) = cache().lock() else { return 0 };
    cache.entries.iter().filter(|(key, _)| key.dir == dir).map(|(_, entry)| entry.runs).sum()
}

fn stamp_of(dir: &Path) -> u64 {
    let Ok(git_dir) = crate::worktrees::git_dir_of(dir) else { return 0 };
    let common = crate::worktrees::common_git_dir_of(dir).unwrap_or_else(|_| git_dir.clone());
    let mut h = DefaultHasher::new();
    for name in ["HEAD", "index", "config.worktree"] {
        hash_file(&mut h, &git_dir.join(name));
    }
    for name in ["config", "packed-refs", "info/exclude"] {
        hash_file(&mut h, &common.join(name));
    }
    let mut budget = STAMP_METADATA_BUDGET;
    hash_shallow_dir(&mut h, &common.join("refs"), 0, &mut budget);
    hash_shallow_dir(&mut h, &common.join("refs/heads"), 1, &mut budget);
    hash_shallow_dir(&mut h, &common.join("reftable"), 0, &mut budget);
    h.finish()
}

fn hash_file(h: &mut DefaultHasher, path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            true.hash(h);
            hash_meta(h, &meta);
        }
        Err(_) => false.hash(h),
    }
}

fn hash_meta(h: &mut DefaultHasher, meta: &std::fs::Metadata) {
    meta.ino().hash(h);
    meta.len().hash(h);
    meta.mtime().hash(h);
    meta.mtime_nsec().hash(h);
    meta.ctime().hash(h);
    meta.ctime_nsec().hash(h);
}

fn hash_shallow_dir(h: &mut DefaultHasher, path: &Path, depth: usize, budget: &mut usize) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    hash_file(h, path);
    let entries = match std::fs::read_dir(path) {
        Ok(read) => read.flatten().map(|e| e.file_name()).collect::<Vec<OsString>>(),
        Err(_) => {
            false.hash(h);
            return;
        }
    };
    let mut names = entries;
    names.sort();
    names.truncate(STAMP_ENTRIES_AT_MOST);
    names.len().hash(h);
    for name in names {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let child = path.join(&name);
        let is_dir = std::fs::symlink_metadata(&child).map(|m| m.is_dir()).unwrap_or(false);
        name.hash(h);
        is_dir.hash(h);
        hash_file(h, &child);
        if is_dir && depth > 0 {
            hash_shallow_dir(h, &child, depth - 1, budget);
        }
    }
}

#[cfg(test)]
mod tests;
