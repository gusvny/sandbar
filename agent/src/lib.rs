//! sandbar's agent runtime: everything the control plane runs IN PROCESS when a model works.
//!
//! The developer round of a task ([`task_agent`]), the reviewer round ([`reviewer`]), the
//! session turn runner ([`turn`]), the background jobs a long command becomes ([`jobs`]),
//! the Seatbelt sandbox and its environment ([`sandbox`]), the
//! rpi-harness transcript helpers ([`transcript`]), the model entry and the fake-model hook
//! ([`model`]), the web tools ([`web`]), the role prompts ([`prompts`]) and the types those
//! rounds exchange ([`types`]).
//! None of it is rewritten: the items moved here from the control plane unchanged, and the
//! control plane re-exports them under their old paths so its API, workflow and CLI keep
//! using them. What stays in the control plane is the HTTP API, the store, the workflow and
//! its activities, landing, the gateway client and the CLI.
//!
//! # What the control plane passes in
//!
//! The runtime never reaches into the control plane; the control plane hands it what it needs
//! through three small traits in [`services`]:
//!
//! - [`services::SessionStore`] is the store operations a round or a turn performs: index a
//!   transcript row, mark a session's transcript path, remember its gateway token, record the
//!   model, read back the message rows, name a project's workspace, and turn a session's
//!   attachments into image blocks. The store itself (SQLite, its schema, its rows) stays in
//!   the control plane; `control::store::Store` implements the trait. The reasons: the store's
//!   shape is the control plane's product state, and the runtime needs ten operations out of
//!   it, not a database.
//! - [`services::Gateway`] is the model gateway client as a round uses it: the proxy URL, the
//!   output-token limit the catalogue declares, issuing a round/turn token, and reading its
//!   usage. The client (HTTP, retries, the admin API) stays in the control plane;
//!   `control::gateway::Gateway` implements the trait. One type is mapped at the boundary: the
//!   gateway's own `Issued` answer becomes [`services::IssuedToken`], of which the runtime
//!   uses only the id and the token.
//! - [`services::Heartbeat`] is an activity heartbeat. `control::activities` wraps Temporal's
//!   `ActivityContext` in a value that implements it, so this crate does not depend on the
//!   Temporal SDK for the one call a round makes.
//!
//! [`services::Ctx`] bundles a store, a gateway and the data directory, which is what the
//! rounds take. It is generic over the two, so in the control plane it holds the real `Store`
//! and `Gateway` and in this crate's tests it holds the same two, built through the dev-only
//! dependency on `sandbar-ctl` that lets the moved tests use the real store and gateway
//! (a legal dev-dependency cycle: only this crate's tests link the control plane).
//!
//! # Types that moved with the runtime
//!
//! A type used by both sides lives in the crate that owns it, and the other side re-exports
//! it, so no caller changes:
//!
//! - [`types`]: `RepoTarget`, `AgentIn`, `ReviewIn`, `ReviewFinding`, `ReviewNote`,
//!   `ReviewVerification`, the rounds' stall windows and cost NOTICE thresholds (and the
//!   reasons a round that stopped at its cost ceiling wrote before 261204),
//!   `task_worktree_dir` and
//!   `PERMISSIONS` (the sandbox checks the role vocabulary) and `SESSION_PERMISSIONS` (a
//!   session's own, which adds `full-access`). The activity INPUTS moved because
//!   they are what a round is handed; the activity OUTPUTS (`AgentOut`, `ReviewOut`) stay in
//!   the control plane, which builds them from a round's own result.
//! - [`transcript::SessionMessageRow`] is the transcript reader's own row shape, which the
//!   store also persists; it lives here and `control::store` re-exports it.
//! - `DEFAULT_CONTEXT_WINDOW` and `DEFAULT_MAX_OUTPUT_TOKENS` ([`model`]) are the model
//!   entry's defaults, which the gateway's catalogue reader also uses; `control::gateway`
//!   re-exports them.
//! - [`git`] (`git`, `git_raw`) is how a round reads HEAD and makes its commit;
//!   `control::project` re-exports it.
//! - [`procs::alive`] is how a transcript lock tells a live writer from a crash's leftovers;
//!   `control::cli::procs` re-exports it.
//! - [`prompts`] loads the default role prompts shipped in `agent/roles/default/`. They moved
//!   with the runtime because they are the text a round gives the model. The project file's
//!   role VALIDATION (which roles a project may declare) stays in the control plane, which
//!   owns the project file and refuses a bad one when it loads.
#![allow(unreachable_pub)]

pub mod budget;
pub mod build_cache;
pub mod experiment;
pub mod git;
pub mod guide;
pub mod history;
pub mod http;
pub mod jobs;
pub mod model;
pub mod procs;
pub mod prompts;
pub mod request;
pub mod reviewer;
pub mod round_token;
pub mod sandbox;
pub mod services;
pub mod sweep;
pub mod task_agent;
pub mod tools;
pub mod trim;
pub mod transcript;
pub mod turn;
pub mod types;
pub mod usage;
pub mod waits;
pub mod web;
pub mod wire;

pub use round_token::{Bearer, Renewal, RenewalRefused, RoundToken};
pub use services::{Ctx, Gateway, Heartbeat, IssuedToken, SessionInfo, SessionStore, TokenStanding};
