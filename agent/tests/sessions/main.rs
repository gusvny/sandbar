use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use async_trait::async_trait;
use rpi_agent::error::AgentError;
use rpi_agent::types::{AgentToolResult, ToolResultPartial};
use rpi_ai::types::{Schema, Tool};
use rpi_harness::session::memory::SystemClock;
use rpi_harness::session::session::DefaultIdGenerator;
use rpi_harness::session::jsonl::JsonlSessionStorage;
use rpi_harness::session::session::Session as HarnessSession;
use rpi_harness::session::types::Entry;
use rpi_ai::types::{Api, AssistantMessage, Content, StopReason, Usage, UserContent, UserMessage};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use sandbar_agent::jobs::{JobRecord, JobSettings, Jobs, read_table};
use sandbar_agent::model::*;
use sandbar_agent::sandbox::*;
use sandbar_agent::types::{FULL_ACCESS, SESSION_PERMISSIONS};
use sandbar_agent::services::*;
use sandbar_agent::tools::*;
use sandbar_agent::transcript::*;
use sandbar_agent::turn::*;
use sandbar_agent::waits::WaitKind;

use sandbar_ctl::gateway::Gateway;
use sandbar_ctl::sessions::{finish_turn, session_messages_read, session_preamble, session_token_ids, stop_all, stop_turn};
use sandbar_ctl::store::{SessionMessageRow, SessionRow, Store};
use sandbar_ctl::test_dir;

mod common;
use common::*;

include!("../common/wait.rs");

include!("model.rs");
include!("sandbox.rs");
include!("transcript.rs");
include!("context.rs");
include!("steering.rs");
include!("waits.rs");
include!("permissions.rs");
include!("tools.rs");
include!("send.rs");
include!("stall.rs");
include!("turns.rs");
include!("locks.rs");
include!("jobs.rs");
include!("window.rs");
include!("records.rs");
include!("context_edit.rs");
include!("conflict.rs");
