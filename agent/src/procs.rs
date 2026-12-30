//! One process check: whether a pid is alive.
//!
//! The transcript lock records the pid that owns a transcript; a lock whose pid is gone is a
//! crash's leftover and is taken over. The check moved here with the transcript helpers;
//! `control::cli::procs` re-exports it for the CLI's own liveness checks.
#![allow(unreachable_pub)]

pub fn alive(pid: u32) -> bool {
    // kill(pid, 0): success or EPERM means a process is there.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}
