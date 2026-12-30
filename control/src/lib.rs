//! sandbar control plane: the HTTP API (127.0.0.1, `/v1`) and, in the same process, the
//! Temporal worker hosting the built-in `quickdev` and `land-only` workflows and sandbar's activities.
#![allow(unreachable_pub)]
pub mod activities;
pub mod agent_runtime;
pub mod api;
pub mod attachments;
pub mod builtin;
pub mod builtin_verify;
pub mod checks;
pub use sandbar_agent::build_cache;
pub mod cli;
pub mod disk;
pub mod docker;
pub mod events;
pub mod fallback;
pub mod files;
pub mod gate;
pub mod gateway;
pub mod git_reads;
pub mod github;
pub mod guide;
pub mod history;
pub mod housekeeping;
pub mod host_gate;
pub mod ids;
pub mod knowledge;
pub mod limits;
pub mod live;
pub mod memory;
pub mod names;
pub mod owner_wake;
pub mod project;
pub mod pr_events;
pub mod pr_batch;
pub mod pr_tracking;
pub mod reconcile;
pub mod reopen;
pub mod repo_open;
pub mod review;
pub mod reviewer;
pub mod roles;
pub mod secret_scan;
pub mod session_queue;
pub mod send;
pub mod session_tools;
pub mod sessions;
pub mod settings;
pub mod store;
pub mod subscriptions;
pub mod task_agent;
pub mod toolchain;
pub mod types;
pub mod usage;
pub mod verification;
pub mod verify_tools;
pub mod workflow;
pub mod worktrees;

pub use temporalio_macros::workflow;
pub use workflow::{LandOnly, Merge, Quickdev};
pub use types::QUEUE;

/// A fresh, uniquely named directory under the system temp dir, for tests. Names come
/// from a process-wide counter and the pid, never from the clock: two tests started in
/// the same nanosecond used to share one SQLite directory and race its schema
/// (`duplicate column name: result`, 3 of 16 runs red on the base).
// A test fixture every crate's tests may use: a fresh, uniquely named temp directory. It is
// not `#[cfg(test)]` so the moved agent-runtime tests (which live in the `sandbar-agent`
// crate and link this one as a dev-dependency) can keep using it.
#[doc(hidden)]
pub fn test_dir(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!("sandbar-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[cfg(test)]
pub fn descriptors_on(path: &std::path::Path) -> Option<usize> {
    let wanted = std::fs::canonicalize(path).ok()?;
    Some(own_descriptors()?.into_iter().filter(|open| std::fs::canonicalize(open).ok() == Some(wanted.clone())).count())
}

#[cfg(all(test, target_os = "macos"))]
fn own_descriptors() -> Option<Vec<std::path::PathBuf>> {
    use std::os::unix::ffi::OsStrExt;
    let entry = std::mem::size_of::<libc::proc_fdinfo>();
    let pid = std::process::id() as libc::c_int;
    let mut room = 512usize;
    let open = loop {
        let mut buf = vec![libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 }; room];
        let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, buf.as_mut_ptr().cast(), (room * entry) as libc::c_int) };
        if n <= 0 {
            return None;
        }
        if (n as usize) < room * entry {
            buf.truncate(n as usize / entry);
            break buf;
        }
        room *= 2;
    };
    let mut paths = Vec::new();
    for fd in open {
        let mut raw = [0u8; libc::PATH_MAX as usize];
        if unsafe { libc::fcntl(fd.proc_fd as libc::c_int, libc::F_GETPATH, raw.as_mut_ptr().cast::<libc::c_void>()) } >= 0 {
            let len = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            paths.push(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&raw[..len])));
        }
    }
    Some(paths)
}

#[cfg(all(test, not(target_os = "macos")))]
fn own_descriptors() -> Option<Vec<std::path::PathBuf>> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    Some(std::fs::read_dir("/proc/self/fd").ok()?.flatten().filter_map(|entry| std::fs::read_link(entry.path()).ok()).collect())
}

/// The version this binary reports: the release version it was cut as, else the crate's package
/// version (development builds).
pub fn version() -> &'static str {
    match option_env!("SANDBAR_RELEASE_VERSION") {
        Some(v) if !v.is_empty() => v,
        _ => env!("CARGO_PKG_VERSION"),
    }
}
