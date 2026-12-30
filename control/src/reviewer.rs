//! The reviewer round of a task: moved to the `sandbar-agent` crate.
//!
//! The round builds an rpi-harness agent with the reviewer role's prompt, the task spec, the
//! changed worktrees' file lists (paths only, never a diff) and the verification results.
//! Commands run under `sandbox-exec` with a profile that allows reads everywhere and writes
//! only in the review's state directory. See `sandbar_agent::reviewer`; this path re-exports
//! it unchanged.
pub use sandbar_agent::reviewer::*;
