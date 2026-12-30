//! The role's tools and the environment each one runs commands in.
//!
//! Read-only turns get the `read` tool only; workspace-write and extended add `write`, `edit`
//! and `bash` through the sandbox's shell shim, with the turn's own environment. A session under
//! `full-access` gets the same tools with no sandbox at all: bash is the host's own shell in the
//! serve process's environment. The reviewer's tools read everywhere and run bash through the
//! read-only profile, with `GIT_OPTIONAL_LOCKS=0` so a read-only `git status` does not try to
//! take the index lock. rpi has no separate grep/find/ls tools: bash covers them.
//!
//! Every bash tool is the job wrapper ([`JobBashTool`]): a command that ends within the turn's
//! wait returns inline, exactly as rpi's bash tool would have answered; one that does not
//! becomes a job and the call returns at once. `job_status` and `job_wait` come with it, for
//! every permission ([`crate::jobs`]).
//!
//! Moved here from `control::sessions`; the session-only extra tools are handed in by the
//! control plane as a list, so this module never sees a control-plane type.
#![allow(unreachable_pub)]
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use rpi_agent::error::AgentError;
use rpi_agent::types::{AgentToolResult, TextContentOrImage, ToolExecutionMode, ToolResultPartial};
use rpi_ai::types::{Schema, Tool};
use rpi_tools::tools::bash::{BashFailureKind, BashInput, BashToolDetails};
use rpi_tools::{
    BashToolOptions, DEFAULT_MAX_BYTES, ExecutionToolContext, OsExecutionEnv, TruncationLimit,
    create_bash_tool, create_edit_tool, create_read_tool, create_write_tool, format_size,
};
use tokio_util::sync::CancellationToken;

use crate::jobs::{JobRecord, JobView, Jobs, OutputState, exit_message, kill_group, started_line};
use crate::sandbox::{CacheClient, SandboxRuntime, sandbox_shell_env_with_cache, session_shell_env_with_cache};
use crate::transcript::{CONTEXT_EDIT_ENTRY_TYPE, HarnessSession};
use serde_json::json;

/// The shell that runs a command when no sandbox stands in front of it.
pub const HOST_SHELL: &str = "/bin/bash";

/// How a job's command is started: the shell, the environment and the directory, exactly as
/// rpi's bash tool would have used them for this turn.
#[derive(Debug, Clone)]
pub struct CommandEnv {
    /// The shell given `-c <command>`: the sandbox's shim for a sandboxed turn, the host's
    /// bash for `full-access`.
    pub shell: PathBuf,
    /// Variables set over the serve process's environment (the sandbox's). `None` inherits
    /// the environment as it is.
    pub env: Option<HashMap<String, String>>,
    pub cwd: PathBuf,
}

/// The role's tools, with the session's default bash deadline and the turn's job table. A task
/// round passes its own budget through `permission_tools_with` instead.
pub fn permission_tools(permission: &str, runtime: Option<&SandboxRuntime>, workspace: &Path, jobs: &Arc<Jobs>) -> anyhow::Result<Vec<Arc<dyn rpi_agent::AgentTool>>> {
    permission_tools_with(permission, runtime, workspace, Some(crate::types::DEFAULT_SESSION_BASH_TIMEOUT_S as f64), jobs)
}

/// How a sandboxed command's environment is assembled from the serve process's, the state
/// directory and the cache client the sandbox prepared: the sandbox's for a task round or a
/// review, a session's own for a session.
type ShellEnvFor = fn(&HashMap<String, String>, &Path, Option<&CacheClient>) -> HashMap<String, String>;

/// The role's tools, with the bash tool's per-command timeout: a command's own deadline, and
/// the job's when it outlives the wait (`None` is the job table's timeout). A task round
/// passes its own budget so one long verification is not cut short before the round's timeout
/// decides. A task round and the reviewer never run unsandboxed: `full-access` is a
/// session's word.
pub fn permission_tools_with_extra(permission: &str, runtime: Option<&SandboxRuntime>, workspace: &Path, bash_timeout: Option<f64>, jobs: &Arc<Jobs>, extra_env: &[(String, String)]) -> anyhow::Result<Vec<Arc<dyn rpi_agent::AgentTool>>> {
    if permission == crate::types::FULL_ACCESS {
        anyhow::bail!("permission {permission:?} is a session's; a task round always runs under the sandbox");
    }
    let timeout = bash_timeout.unwrap_or(jobs.settings().timeout_s as f64);
    tools_with(permission, runtime, workspace, timeout, sandbox_shell_env_with_cache, jobs, extra_env)
}

pub fn permission_tools_with(permission: &str, runtime: Option<&SandboxRuntime>, workspace: &Path, bash_timeout: Option<f64>, jobs: &Arc<Jobs>) -> anyhow::Result<Vec<Arc<dyn rpi_agent::AgentTool>>> {
    permission_tools_with_extra(permission, runtime, workspace, bash_timeout, jobs, &[])
}

/// The permission's tools in the environment `env_for` assembles for a sandboxed command.
/// `full-access` is a session permission: its commands run with no sandbox, in the host's own
/// environment (the serve process's, the whole file system, the network), with the same bash
/// timeout as a sandboxed turn. Every sandboxed permission that writes needs the runtime the
/// sandbox prepared; without one the turn is refused by name, never run unsandboxed.
fn tools_with(permission: &str, runtime: Option<&SandboxRuntime>, workspace: &Path, bash_timeout: f64, env_for: ShellEnvFor, jobs: &Arc<Jobs>, extra_env: &[(String, String)]) -> anyhow::Result<Vec<Arc<dyn rpi_agent::AgentTool>>> {
    let mut tools: Vec<Arc<dyn rpi_agent::AgentTool>> = Vec::new();
    let command_env = match permission {
        "read-only" => None,
        "workspace-write" | "extended" => {
            let Some(rt) = runtime else {
                anyhow::bail!("sandbox-exec is not available on this host; the turn was refused instead of running commands unsandboxed");
            };
            let serve_env: HashMap<String, String> = std::env::vars().collect();
            let mut env = env_for(&serve_env, &rt.state_dir, rt.cache.as_ref());
            for (k, v) in extra_env {
                env.insert(k.clone(), v.clone());
            }
            Some(CommandEnv { shell: rt.shell.clone(), env: Some(env), cwd: workspace.to_path_buf() })
        }
        // The host's own shell and environment: no profile, no shim, no environment of ours.
        "full-access" => Some(CommandEnv { shell: PathBuf::from(HOST_SHELL), env: None, cwd: workspace.to_path_buf() }),
        other => anyhow::bail!("permission {other:?} is not one of read-only | workspace-write | extended | full-access"),
    };
    if let Some(env) = &command_env {
        // The inner tool stands for the schema (the model's contract with bash is unchanged).
        let inner = rpi_bash_tool(env, bash_timeout);
        tools.push(create_read_tool(&inner_context(env), None));
        tools.push(create_write_tool(&inner_context(env)));
        tools.push(create_edit_tool(&inner_context(env)));
        tools.push(Arc::new(JobBashTool { inner, jobs: jobs.clone(), command_env: env.clone(), timeout_s: bash_timeout }));
    } else {
        let env: Arc<dyn rpi_tools::ExecutionEnv> = Arc::new(OsExecutionEnv::with_cwd(workspace.to_path_buf()));
        let ctx = ExecutionToolContext::new(env, None);
        tools.push(create_read_tool(&ctx, None));
    }
    // The job tools are read-only: every permission gets them, the reviewer included.
    tools.extend(jobs.tools());
    Ok(tools)
}

/// The context rpi's file tools run in for a command environment.
fn inner_context(env: &CommandEnv) -> ExecutionToolContext {
    let e = Arc::new(OsExecutionEnv::with_cwd(env.cwd.clone()).with_shell_path(env.shell.clone()).with_shell_env(env.env.clone().unwrap_or_default()));
    ExecutionToolContext::new(e.clone(), Some(e))
}

/// The review's command environment: the ordinary sandboxed environment plus
/// `GIT_OPTIONAL_LOCKS=0`. The worktree is read-only, so `git status` must not try to take
/// its optional index lock (the profile would deny the write and git would warn).
pub fn review_shell_env(serve_env: &HashMap<String, String>, state_dir: &Path) -> HashMap<String, String> {
    review_shell_env_with_cache(serve_env, state_dir, None)
}

/// [`review_shell_env`] for a review that may use the shared build cache as a client.
pub fn review_shell_env_with_cache(serve_env: &HashMap<String, String>, state_dir: &Path, cache: Option<&CacheClient>) -> HashMap<String, String> {
    let mut env = sandbox_shell_env_with_cache(serve_env, state_dir, cache);
    env.insert("GIT_OPTIONAL_LOCKS".into(), "0".into());
    env
}

/// The reviewer's tools: read everywhere, and bash through the read-only sandbox. There is
/// no write or edit tool; a command that tries to write a worktree is denied by the profile.
pub fn review_tools(runtime: &SandboxRuntime, workspace: &Path, bash_timeout: Option<f64>, jobs: &Arc<Jobs>) -> Vec<Arc<dyn rpi_agent::AgentTool>> {
    let serve_env: HashMap<String, String> = std::env::vars().collect();
    let timeout = bash_timeout.unwrap_or(jobs.settings().timeout_s as f64);
    let command_env = CommandEnv { shell: runtime.shell.clone(), env: Some(review_shell_env_with_cache(&serve_env, &runtime.state_dir, runtime.cache.as_ref())), cwd: workspace.to_path_buf() };
    let inner = rpi_bash_tool(&command_env, timeout);
    let mut tools = vec![
        create_read_tool(&inner_context(&command_env), None),
        Arc::new(JobBashTool { inner, jobs: jobs.clone(), command_env, timeout_s: timeout }) as Arc<dyn rpi_agent::AgentTool>,
    ];
    tools.extend(jobs.tools());
    tools
}

/// A session's tools: the permission's tools in the session's own environment, with a
/// bash result that names the deadline the way the session spec does ("timed out after 120 s").
/// The deadline is the turn's (`SessionTurnInput::bash_timeout_s`), and it is the job's too;
/// `full-access` gets the same tools with no sandbox at all, and the same deadline. A task
/// round keeps its declared timeout and rpi's own words, so it uses `permission_tools_with`
/// directly.
pub fn session_tools(permission: &str, runtime: Option<&SandboxRuntime>, workspace: &Path, bash_timeout: f64, jobs: &Arc<Jobs>) -> anyhow::Result<Vec<Arc<dyn rpi_agent::AgentTool>>> {
    let mut tools = tools_with(permission, runtime, workspace, bash_timeout, session_shell_env_with_cache, jobs, &[])?;
    for tool in &mut tools {
        if tool.schema().name == "bash" {
            *tool = Arc::new(SessionBashTool { inner: Arc::clone(tool) });
        }
    }
    Ok(tools)
}

/// rpi's own bash tool in a command environment. The wrapper keeps it for its schema, and the
/// tests answer the same command through both to show an inline result is unchanged.
pub fn rpi_bash_tool(env: &CommandEnv, timeout_s: f64) -> Arc<dyn rpi_agent::AgentTool> {
    create_bash_tool(&inner_context(env), Some(BashToolOptions { default_timeout: Some(timeout_s), ..Default::default() }))
}

pub struct ContextEditState {
    policy: crate::history::HistoryPolicy,
    config: StdMutex<crate::history::EditConfig>,
    session: StdMutex<Option<HarnessSession>>,
    harness: StdMutex<Option<rpi_harness::agent_harness::WeakAgentHarness>>,
    pending: StdMutex<Vec<crate::history::ContextEdit>>,
    applied: StdMutex<Vec<crate::history::ContextEdit>>,
    overflow: StdMutex<Option<Overflow>>,
    trim_allowed: StdMutex<bool>,
    frame: StdMutex<Option<crate::budget::Frame>>,
    selection: StdMutex<Option<crate::budget::Selection>>,
    trace: StdMutex<Option<std::sync::Weak<crate::request::CallTrace>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overflow {
    pub tokens: usize,
    pub window: usize,
    pub cut: Vec<String>,
}

impl Overflow {
    pub fn message(&self) -> String {
        let cut = if self.cut.is_empty() {
            "you cut nothing this turn".to_owned()
        } else {
            format!("you cut {} ({})", self.cut.len(), self.cut.join("; "))
        };
        format!(
            "the context is full: {} of a {} window after this turn's edits, and a call that does not fit is not sent (nothing was truncated). {cut}. `continue` (your next message, or the person's) resumes from the kept work; the transcript still holds everything.",
            crate::history::tokens_short(self.tokens),
            crate::history::tokens_short(self.window)
        )
    }
}

impl ContextEditState {
    pub fn new(policy: crate::history::HistoryPolicy) -> Arc<Self> {
        Arc::new(Self {
            policy,
            config: StdMutex::new(crate::history::EditConfig::of(&policy, 0, 0)),
            session: StdMutex::new(None),
            harness: StdMutex::new(None),
            pending: StdMutex::new(Vec::new()),
            applied: StdMutex::new(Vec::new()),
            overflow: StdMutex::new(None),
            trim_allowed: StdMutex::new(false),
            frame: StdMutex::new(None),
            selection: StdMutex::new(None),
            trace: StdMutex::new(None),
        })
    }

    pub fn set_budget(&self, frame: crate::budget::Frame) {
        *self.frame.lock().unwrap() = Some(frame);
    }

    pub fn set_trace(&self, trace: &Arc<crate::request::CallTrace>) {
        *self.trace.lock().unwrap() = Some(Arc::downgrade(trace));
    }

    pub fn selection(&self) -> Option<crate::budget::Selection> {
        self.selection.lock().unwrap().clone()
    }

    pub fn set_session(&self, session: &HarnessSession) {
        *self.session.lock().unwrap() = Some(session.clone());
    }

    pub fn set_harness(&self, harness: &rpi_harness::agent_harness::AgentHarness) {
        *self.harness.lock().unwrap() = Some(harness.downgrade());
    }

    pub fn measure(&self, system_tokens: usize, model_window: usize) {
        *self.config.lock().unwrap() = crate::history::EditConfig::of(&self.policy, model_window, system_tokens);
    }

    pub fn overflow(&self) -> Option<Overflow> {
        self.overflow.lock().unwrap().clone()
    }

    pub fn applied(&self) -> Vec<crate::history::ContextEdit> {
        self.applied.lock().unwrap().clone()
    }

    fn session(&self) -> Option<HarnessSession> {
        self.session.lock().unwrap().clone()
    }

    pub async fn flush(&self) -> anyhow::Result<()> {
        let pending: Vec<crate::history::ContextEdit> = std::mem::take(&mut *self.pending.lock().unwrap());
        if pending.is_empty() {
            return Ok(());
        }
        let Some(session) = self.session() else { anyhow::bail!("the context is not open") };
        for edit in pending {
            session.append_custom_entry(CONTEXT_EDIT_ENTRY_TYPE, Some(edit.data())).await.map_err(|e| anyhow::anyhow!("{e}"))?;
            self.applied.lock().unwrap().push(edit);
        }
        Ok(())
    }

    pub async fn project(&self, given: Vec<rpi_agent::AgentMessage>) -> Vec<rpi_agent::AgentMessage> {
        let Some(session) = self.session() else { return given };
        if let Err(e) = self.flush().await {
            eprintln!("[turn] cannot record a context edit: {e:#}");
            return given;
        }
        let entries = match session.find_entries(&rpi_harness::session::types::EntryQuery { order: Some(rpi_harness::session::types::EntryOrder::OldestFirst), ..Default::default() }).await {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("[turn] cannot read the transcript to trim the context: {e}");
                return given;
            }
        };
        let trace = self.trace.lock().unwrap().as_ref().and_then(|t| t.upgrade());
        let frame = self.frame.lock().unwrap().clone();
        let messages = match frame {
            Some(frame) => {
                let frame = match trace.as_ref().and_then(|trace| trace.answered()) {
                    Some(answered) => frame.anchored(answered),
                    None => frame,
                };
                let (selection, window) = crate::budget::select(&entries, &self.policy, frame.clone());
                *self.frame.lock().unwrap() = Some(frame.clone().with_pin(selection.pin.clone()));
                self.selection.lock().unwrap().get_or_insert(selection.clone());
                if let Some(trace) = &trace {
                    trace.selected(&window, selection.raw_estimate, frame);
                }
                crate::budget::project(&window)
            }
            None => crate::history::project(&entries, &self.policy),
        };
        let config = *self.config.lock().unwrap();
        let tokens: usize = config.system_tokens + messages.iter().map(crate::history::message_tokens).sum::<usize>();
        let hard = config.context_window;
        let limit = config.trim_window();
        if hard > 0 && tokens > limit {
            let over_hard = tokens > hard;
            let mut trim_allowed = self.trim_allowed.lock().unwrap();
            let cut = self.applied.lock().unwrap().iter().map(|edit| edit.line()).collect();
            *self.overflow.lock().unwrap() = Some(Overflow { tokens, window: hard, cut });
            if over_hard || *trim_allowed {
                *trim_allowed = false;
                if let Some(harness) = self.harness.lock().unwrap().as_ref().and_then(|h| h.upgrade()) {
                    let _ = harness.stop_preserving_queue();
                }
            } else {
                *trim_allowed = true;
            }
        } else {
            *self.trim_allowed.lock().unwrap() = false;
            *self.overflow.lock().unwrap() = None;
        }
        messages
    }

    pub fn tool(self: &Arc<Self>) -> Arc<dyn rpi_agent::AgentTool> {
        Arc::new(ContextEditTool { state: Arc::clone(self), schema: context_edit_schema() })
    }
}

struct ContextEditTool {
    state: Arc<ContextEditState>,
    schema: Tool,
}

fn context_edit_schema() -> Tool {
    Tool {
        name: "context_edit".into(),
        description: "Trim your own context: name the ids of the entries to drop from what you are given, and say why in one line. The harness replaces them in your context from the next call with one row saying what you cut; the transcript keeps every message. Call it with no ids to be shown the ids you may cut and their sizes. Kept by name, never cut: the role prompt, the person's newest message (the instruction), the last few tool results, and a verification receipt.".into(),
        parameters: Schema::new(json!({
            "type": "object",
            "properties": {
                "ids": { "type": "array", "items": { "type": "string" }, "description": "The entry ids to drop, as `context_edit` with no ids lists them. A step and the tool results it called for are dropped together." },
                "reason": { "type": "string", "description": "One line of why, kept in the transcript with the ids." }
            },
            "additionalProperties": false
        })),
        constrained_sampling: None,
    }
}

#[async_trait]
impl rpi_agent::AgentTool for ContextEditTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }

    fn label(&self) -> &str {
        "context_edit"
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Sequential
    }

    async fn execute(
        &self,
        _tool_call_id: &str,
        params: serde_json::Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let Some(session) = self.state.session() else {
            return Err(AgentError::Tool("context_edit: the context is not open yet".into()));
        };
        let ids: Vec<String> = params
            .get("ids")
            .and_then(serde_json::Value::as_array)
            .map(|ids| ids.iter().filter_map(serde_json::Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        let reason = params.get("reason").and_then(serde_json::Value::as_str).unwrap_or("");
        let entries = session
            .find_entries(&rpi_harness::session::types::EntryQuery { order: Some(rpi_harness::session::types::EntryOrder::OldestFirst), ..Default::default() })
            .await
            .map_err(|e| AgentError::Tool(format!("context_edit: cannot read the transcript: {e}")))?;
        let config = *self.state.config.lock().unwrap();
        if ids.is_empty() {
            let inventory = crate::history::inventory(&entries, &self.state.policy, config.keep_results, config.system_tokens);
            return Ok(AgentToolResult { content: vec![TextContentOrImage::text(crate::history::listing(&inventory))], details: json!({"listing": true}), usage: None, added_tool_names: vec![], terminate: false });
        }
        match crate::history::edit(&entries, &self.state.policy, &config, &ids, reason) {
            Ok(outcome) => {
                let line = outcome.edit.line();
                let fits = outcome.fits;
                self.state.pending.lock().unwrap().push(outcome.edit);
                let text = if fits {
                    format!("{line}. It applies from your next call; the transcript keeps every dropped message.")
                } else {
                    format!("{line}. The context still does not fit the model's window, so this turn ends here: `continue` resumes from the kept work, and nothing was truncated.")
                };
                Ok(AgentToolResult { content: vec![TextContentOrImage::text(text)], details: json!({"line": line, "fits": fits}), usage: None, added_tool_names: vec![], terminate: false })
            }
            Err(refusal) => Ok(AgentToolResult { content: vec![TextContentOrImage::text(format!("context_edit refused: {refusal}"))], details: json!({"refused": true}), usage: None, added_tool_names: vec![], terminate: false }),
        }
    }
}

/// How a wait on a command ended.
enum Ended {
    Exited(std::io::Result<std::process::ExitStatus>),
    /// The call's wait passed and the command still runs: it is a job.
    Waited,
    /// The command's own deadline passed.
    TimedOut,
    /// The agent loop cancelled the call (a stop).
    Cancelled,
}

/// The bash tool of every agent: rpi's bash tool's schema and result format, with a call that
/// never holds the model past the turn's wait. A command that ends within the wait is answered
/// inline exactly as rpi's tool would. Past the wait the command is a job ([`crate::jobs`]):
/// it keeps running in its own process group under the same shell and environment, its output
/// goes to a file under the state directory, and the call returns "job 7 started · still
/// running · N lines so far". A watcher then waits on the process for the job's timeout; the
/// runner delivers its exit to the agent loop.
pub struct JobBashTool {
    /// rpi's bash tool: the schema, the label and the execution mode come from it.
    pub inner: Arc<dyn rpi_agent::AgentTool>,
    /// The turn's job table.
    pub jobs: Arc<Jobs>,
    /// How the command is started.
    pub command_env: CommandEnv,
    /// The command's own deadline in seconds, which is the job's too: the model may ask for
    /// less, never for more.
    pub timeout_s: f64,
}

/// The session's bash tool: the job wrapper, with the timeout sentence the session spec
/// names. The command itself has already been killed by then, and the output captured so
/// far is kept in the result.
struct SessionBashTool {
    inner: Arc<dyn rpi_agent::AgentTool>,
}

#[async_trait]
impl rpi_agent::AgentTool for SessionBashTool {
    fn schema(&self) -> &Tool {
        self.inner.schema()
    }

    fn label(&self) -> &str {
        self.inner.label()
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        self.inner.execution_mode()
    }

    fn prepare_arguments(&self, args: serde_json::Value) -> Result<serde_json::Value, AgentError> {
        self.inner.prepare_arguments(args)
    }

    async fn execute(
        &self,
        tool_call_id: &str,
        params: serde_json::Value,
        signal: CancellationToken,
        on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        match self.inner.execute(tool_call_id, params, signal, on_update).await {
            Ok(result) => Ok(result),
            Err(AgentError::StructuredTool(mut result)) => {
                for block in &mut result.content {
                    if let TextContentOrImage::Text(text) = block {
                        text.text = session_timeout_sentence(&text.text);
                    }
                }
                Err(AgentError::StructuredTool(result))
            }
            Err(AgentError::Tool(message)) => Err(AgentError::Tool(session_timeout_sentence(&message))),
            Err(other) => Err(other),
        }
    }
}

#[async_trait]
impl rpi_agent::AgentTool for JobBashTool {
    fn schema(&self) -> &Tool {
        self.inner.schema()
    }

    fn label(&self) -> &str {
        "bash"
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        self.inner.execution_mode()
    }

    fn prepare_arguments(&self, args: serde_json::Value) -> Result<serde_json::Value, AgentError> {
        self.inner.prepare_arguments(args)
    }

    async fn execute(
        &self,
        _tool_call_id: &str,
        params: serde_json::Value,
        signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let input: BashInput = serde_json::from_value(params.clone()).map_err(|e| AgentError::Validation(format!("bash input invalid: {e}")))?;
        // rpi's timeout rule: the model's number, else the turn's; finite, positive, and at
        // most what its own clock allows. The turn's is also the ceiling, as the stall
        // detector's ten minutes were before jobs (a job does not count towards the stall, so
        // nothing else would end a command the model gave a longer timeout).
        let asked = input.timeout.unwrap_or(self.timeout_s);
        if !asked.is_finite() || asked <= 0.0 {
            return Err(AgentError::Tool("Invalid timeout: must be a finite number of seconds".into()));
        }
        const MAX_TIMEOUT_S: f64 = 2_147_483_647.0 / 1000.0;
        if asked > MAX_TIMEOUT_S {
            return Err(AgentError::Tool(format!("Invalid timeout: maximum is {MAX_TIMEOUT_S} seconds")));
        }
        let timeout = asked.min(self.timeout_s);
        // The command's clock starts here: its own deadline counts from it, through the wait
        // and through the job it may become, and so does the call's wait below.
        let started = tokio::time::Instant::now();
        let started_ms = crate::transcript::now_ms();
        let deadline = started + Duration::from_secs_f64(timeout);
        // The output goes to a file under the state directory from the first byte; it is
        // named for the job when the command turns out to be one.
        let output = self.jobs.new_output();
        let mut child = spawn(&self.command_env, &input.command, &output, self.jobs.turn()).map_err(|e| AgentError::Tool(format!("failed to spawn shell: {e}")))?;
        let pid = child.id().ok_or_else(|| AgentError::Tool("the shell started without a pid".to_owned()))?;
        self.jobs.started(pid);
        // If this call is dropped before the command settled, the guard kills the group and
        // removes the file nobody will read.
        let mut guard = GroupGuard { pid: Some(pid), pending: Some(output.clone()) };
        // How the job is stopped once the call has returned.
        let cancel = CancellationToken::new();
        // The wait counts from the command's start, as its deadline does: the call holds the
        // model at most `wait_s`, however long a loaded machine took to spawn the shell. What
        // the spawn took comes out of the wait, so a slow machine shortens the wait rather
        // than lengthening the call.
        let wait = Duration::from_secs(self.jobs.settings().wait_s.max(1)).saturating_sub(started.elapsed());
        let ended = tokio::select! {
            status = child.wait() => Ended::Exited(status),
            _ = tokio::time::sleep(wait) => Ended::Waited,
            _ = tokio::time::sleep_until(deadline) => Ended::TimedOut,
            _ = signal.cancelled() => Ended::Cancelled,
        };
        // rpi's exit code: the status's, or 0 when the process was killed by a signal; none
        // at all for a timeout or an abort, as rpi's capture reports none.
        let reaped = |status: std::io::Result<std::process::ExitStatus>| status.map(|s| s.code().unwrap_or(0)).map_err(|e| AgentError::Tool(format!("child wait failed: {e}")));
        let mut state = OutputState::default();
        let settled: Option<(Option<i32>, Option<String>)> = match ended {
            Ended::Exited(status) => Some((Some(reaped(status)?), None)),
            Ended::TimedOut => {
                kill_group(pid);
                reaped(child.wait().await)?;
                Some((None, Some(format!("Command timed out after {timeout}s"))))
            }
            Ended::Cancelled => {
                kill_group(pid);
                reaped(child.wait().await)?;
                Some((None, Some("Command aborted".to_owned())))
            }
            Ended::Waited => None,
        };
        if let Some((code, failure)) = settled {
            self.jobs.ended(pid);
            guard.disarm();
            state.drain(&output);
            state.close();
            let kept = self.jobs.keep_inline(&output);
            return finish_inline(&state, code, failure, &kept);
        }
        // The command outlived the call: it is a job now.
        state.poll(&output);
        let lines = state.total_lines();
        let tail = state.tail().to_owned();
        let record = self.jobs.register(&input.command, pid, &output, cancel.clone(), started_ms);
        // The output file is the job's now. The guard stays armed for the watcher, which
        // kills the group if it is dropped before the process ends (a shutdown).
        guard.pending = None;
        let text = started_line(&record, lines, &tail);
        let jobs = self.jobs.clone();
        let id = record.id;
        tokio::spawn(async move {
            let mut guard = guard;
            let ended = tokio::select! {
                status = child.wait() => Ended::Exited(status),
                _ = tokio::time::sleep_until(deadline) => Ended::TimedOut,
                _ = cancel.cancelled() => Ended::Cancelled,
            };
            // How an ended process reads: its code (`None` when a signal killed it), and the
            // reason when the code alone does not say what happened.
            let reaped = |status: Option<std::process::ExitStatus>, reason: Option<String>| {
                let code = status.and_then(|s| s.code());
                let reason = reason.or_else(|| status.and_then(|s| std::os::unix::process::ExitStatusExt::signal(&s)).map(|n| format!("killed by signal {n}")));
                (code, reason)
            };
            let (code, status, reason) = match ended {
                Ended::Exited(status) => {
                    guard.disarm();
                    let (code, reason) = reaped(status.ok(), None);
                    (code, "finished", reason)
                }
                Ended::TimedOut => {
                    // The deadline passed: the group is killed. Where no signal can be
                    // delivered (a sandbox that allows signals only to self) the timeout is
                    // still recorded now, and the process is reaped when it ends by itself.
                    let reason = Some(format!("timed out after {} s", timeout.floor() as u64));
                    let killed = kill_group(pid);
                    guard.disarm();
                    if killed {
                        let (code, reason) = reaped(child.wait().await.ok(), reason);
                        (code, "timed_out", reason)
                    } else {
                        tokio::spawn(async move { let _ = child.wait().await; });
                        (None, "timed_out", reason)
                    }
                }
                Ended::Cancelled => {
                    kill_group(pid);
                    tokio::spawn(async move { let _ = child.wait().await; });
                    guard.disarm();
                    (None, "stopped", None)
                }
                Ended::Waited => unreachable!("the watcher waits without a limit on the wait"),
            };
            let _ = jobs.finish(id, code, status, reason.as_deref());
            jobs.ended(pid);
        });
        Ok(AgentToolResult {
            content: vec![TextContentOrImage::text(text)],
            details: serde_json::json!({
                "job": {
                    "id": record.id,
                    "pid": record.pid,
                    "status": record.status,
                    "command": record.command,
                    "output": record.output,
                    "started_ms": record.started_ms,
                    "lines": lines,
                }
            }),
            ..Default::default()
        })
    }
}

/// Start a command the way rpi's bash tool does (`OsExecutionEnv::exec_inner`): its own
/// process group, the non-interactive defaults, the inherited environment without the host's
/// private plumbing, the turn's variables over it, stdin closed, stdout and stderr appended
/// to the same file. A working directory that does not exist is refused in rpi's words.
fn spawn(env: &CommandEnv, command: &str, output: &Path, turn: &str) -> std::io::Result<tokio::process::Child> {
    use std::os::unix::fs::OpenOptionsExt as _;
    if !env.cwd.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("Working directory does not exist: {}\nCannot execute bash commands.", env.cwd.display())));
    }
    let mut cmd = tokio::process::Command::new(&env.shell);
    cmd.arg("-c").arg(command).current_dir(&env.cwd);
    for (k, v) in [("GIT_TERMINAL_PROMPT", "0"), ("GCM_INTERACTIVE", "Never"), ("SSH_ASKPASS_REQUIRE", "never")] {
        cmd.env(k, v);
    }
    cmd.env(crate::sweep::TURN_VAR, turn);
    // The serve process's environment without the host's private plumbing (`RPI_SESSION_ID`
    // and the like describe this process, not the shell), then the turn's variables over it.
    for (k, _) in std::env::vars() {
        if rpi_tools::is_host_private_env(&k) {
            cmd.env_remove(k);
        }
    }
    if let Some(turn_env) = &env.env {
        for (k, v) in turn_env {
            cmd.env(k, v);
        }
    }
    // A new command starts with an empty file (one a crashed process left under this name
    // is not its output); stdout and stderr share one appending descriptor, so their
    // lines land in the order they were written.
    let _ = std::fs::remove_file(output);
    let file = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(output)?;
    cmd.stdin(Stdio::null()).stdout(file.try_clone()?).stderr(file).process_group(0);
    cmd.spawn()
}

/// Kills the command's process group, and removes the output file nobody will read, if the
/// call that started it is dropped before the process ended (an abort, a shutdown).
struct GroupGuard {
    pid: Option<u32>,
    /// The pending output file, until the command settled or became a job.
    pending: Option<PathBuf>,
}

impl GroupGuard {
    fn disarm(&mut self) {
        self.pid = None;
        self.pending = None;
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take() {
            kill_group(pid);
        }
        if let Some(pending) = self.pending.take() {
            let _ = std::fs::remove_file(pending);
        }
    }
}

/// A command that ended within the call: rpi's result, built as its `build_bash_output` and
/// its failure paths build it. `failure` is rpi's own sentence for a timeout or an abort.
fn finish_inline(state: &OutputState, exit_code: Option<i32>, failure: Option<String>, output: &Path) -> Result<AgentToolResult, AgentError> {
    let view = state.view();
    let keep = view.truncated.then_some(output);
    let (text, details) = build_output(state, keep);
    if keep.is_none() {
        // Nothing was cut: the file is not the record of anything.
        let _ = std::fs::remove_file(output);
    }
    let details = BashToolDetails { exit_code, ..details };
    let fail = |message: String, kind: BashFailureKind| -> AgentError {
        let details = BashToolDetails { failure_kind: Some(kind), ..details.clone() };
        AgentError::StructuredTool(Box::new(AgentToolResult {
            content: vec![TextContentOrImage::text(message)],
            details: serde_json::to_value(&details).unwrap_or(serde_json::Value::Null),
            ..Default::default()
        }))
    };
    if let Some(sentence) = failure {
        let kind = if sentence.starts_with("Command timed out") { BashFailureKind::Timeout } else { BashFailureKind::Cancelled };
        return Err(fail(append_status(&text, sentence), kind));
    }
    if let Some(code) = exit_code.filter(|c| *c != 0) {
        return Err(fail(append_status(&text, format!("Command exited with code {code}")), BashFailureKind::CommandFailed));
    }
    Ok(AgentToolResult {
        content: vec![TextContentOrImage::text(if text.is_empty() { "(no output)".to_owned() } else { text })],
        details: serde_json::to_value(&details).unwrap_or(serde_json::Value::Null),
        ..Default::default()
    })
}

/// The output text and details of a finished capture, as rpi's `build_bash_output`: the
/// truncation notice names the kept file.
fn build_output(state: &OutputState, full_output_path: Option<&Path>) -> (String, BashToolDetails) {
    let capture = state.view();
    let mut output_text = capture.content.clone();
    let details = if capture.truncated {
        let t = &capture;
        let start_line = t.total_lines.saturating_sub(t.output_lines) + 1;
        let end_line = t.total_lines;
        let path_str = full_output_path.map(|p| p.to_string_lossy().into_owned());
        let full_output = path_str.as_deref().map_or_else(|| "Full output unavailable".to_owned(), |path| format!("Full output: {path}"));
        if t.last_line_partial {
            output_text.push_str(&format!("\n\n[Showing last {} of line {end_line} (line is {}). {full_output}]", format_size(t.output_bytes), format_size(state.last_line_bytes())));
        } else if t.truncated_by == Some(TruncationLimit::Lines) {
            output_text.push_str(&format!("\n\n[Showing lines {start_line}-{end_line} of {}. {full_output}]", t.total_lines));
        } else {
            output_text.push_str(&format!("\n\n[Showing lines {start_line}-{end_line} of {} ({} limit). {full_output}]", t.total_lines, format_size(DEFAULT_MAX_BYTES)));
        }
        BashToolDetails { truncation: Some(capture.clone()), full_output_path: path_str, exit_code: None, failure_kind: None }
    } else {
        BashToolDetails { truncation: None, full_output_path: None, exit_code: None, failure_kind: None }
    };
    (output_text, details)
}

fn append_status(output_text: &str, status: String) -> String {
    if output_text.is_empty() { status } else { format!("{output_text}\n\n{status}") }
}

/// rpi says "Command timed out after 120s"; a session's result says "timed out after 120 s",
/// with the output that came before it left above the sentence.
pub fn session_timeout_sentence(text: &str) -> String {
    const PREFIX: &str = "Command timed out after ";
    let Some(start) = text.find(PREFIX) else { return text.to_owned() };
    let rest = &text[start + PREFIX.len()..];
    let Some(end) = rest.find('s') else { return text.to_owned() };
    let seconds = &rest[..end];
    if seconds.parse::<f64>().is_err() {
        return text.to_owned();
    }
    let seconds = seconds.trim_end_matches(".0");
    format!("{}timed out after {seconds} s{}", &text[..start], &rest[end + 1..])
}

/// The exit message of a job, as the runner delivers it to the loop.
pub fn job_exit_message(record: &JobRecord, view: &JobView) -> String {
    exit_message(record, crate::transcript::now_ms(), view.lines, &view.tail)
}

#[cfg(test)]
mod tests {
    use super::session_timeout_sentence;

    #[test]
    fn a_timeout_names_the_seconds_and_keeps_the_output_so_far() {
        assert_eq!(
            session_timeout_sentence("before\n\nCommand timed out after 120s"),
            "before\n\ntimed out after 120 s"
        );
        assert_eq!(session_timeout_sentence("no timeout here"), "no timeout here");
        assert_eq!(session_timeout_sentence("Command aborted"), "Command aborted");
    }
}
