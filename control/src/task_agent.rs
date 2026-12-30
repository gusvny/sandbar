//! The developer round of a task: moved to the `sandbar-agent` crate.
//!
//! The round builds an rpi-harness agent with the role's prompt, the task spec (plus the
//! findings on a rework round), the role's model and permission tool allowlist, and a
//! per-round gateway token. Commands run under `sandbox-exec`, and the round commits every
//! changed worktree as `sandbar-agent` after a `done` report. See
//! `sandbar_agent::task_agent` for the whole thing; this path re-exports it unchanged.
pub use sandbar_agent::task_agent::*;
