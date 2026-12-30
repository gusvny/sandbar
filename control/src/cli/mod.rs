//! The command line: every subcommand other than `serve` lives here (one module per group).
#![allow(unreachable_pub)]
pub mod args;
pub mod bot;
pub mod check;
pub mod client;
pub mod doctor;
pub mod events;
pub mod guide;
pub mod history;
pub mod lifecycle;
pub mod merge;
pub mod migrate;
pub mod paths;
pub mod procs;
pub mod project;
pub mod release;
pub mod request;
pub mod session;
pub mod setup;
pub mod task;
pub mod ui;
