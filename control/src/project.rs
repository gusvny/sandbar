//! The project loader: resolve `<workspace>/sandbar.project`, parse the TOML, validate it,
//! check the repositories, and report which commit the declaration comes from.
//!
//! Every refusal names the check that failed (`Refusal.reason`), never a bare "invalid file".
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A named refusal: which check failed and what it found.
#[derive(Debug, Clone, Serialize)]
pub struct Refusal {
    pub check: &'static str,
    pub reason: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.check, self.reason)
    }
}

fn refuse(check: &'static str, reason: impl Into<String>) -> Refusal {
    Refusal { check, reason: reason.into() }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Repository {
    pub id: String,
    pub branch: String,
    pub mode: String,
}

pub const BUILTIN_WORKFLOWS: &[&str] = &["builtin.quickdev", "builtin.land-only", "builtin.merge"];

pub fn known_workflow(name: &str) -> bool {
    BUILTIN_WORKFLOWS.contains(&name)
}

/// The built-in verification tools a `tool = "builtin.<name>"` may name.
pub const BUILTIN_VERIFICATIONS: &[&str] = crate::builtin::BUILTIN_TOOLS;

/// Approval points a workflow may declare with `approve`. Today one: `landing`, the task
/// waits for a person after the verifications are green and before anything lands.
pub const APPROVAL_POINTS: &[&str] = &["landing"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDef {
    pub definition: String,
    /// `Some("landing")`: after every verification is green the task waits for a person
    /// (`POST /v1/tasks/{id}/approve` or `/reject`) before landing. Absent: no approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve: Option<String>,
    /// How many rework rounds the review may ask for before the task waits for a person
    /// (`[workflows.quickdev] rework_limit`). Absent: 5.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rework_limit: Option<i64>,
    /// An explicit review wall-clock limit in seconds (`review_timeout`). Absent: no
    /// wall-clock limit. The review is stopped by its stall detector; its cost thresholds are
    /// notice points and stop nothing (261204).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_timeout: Option<u64>,
    /// The review's stall window in seconds (`review_stall_s`). Absent: 300.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_stall_s: Option<u64>,
    /// A review's input-token NOTICE POINT (`review_token_budget`). Absent: 10,000,000. A
    /// review that passes it records one notice line and runs on to its own report: counted,
    /// not a ceiling, and never a failed review (261204).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_token_budget: Option<u64>,
    /// A review's turn notice point (`review_turn_budget`). Absent: 300. Counted like the
    /// token one, and never a reason to stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_turn_budget: Option<u64>,
    /// An explicit developer-round wall-clock limit in seconds (`agent_timeout`). Absent: no
    /// wall-clock limit. The round is stopped by its stall detector; its cost thresholds are
    /// notice points and stop nothing (261204).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_timeout: Option<u64>,
    /// The developer round's stall window in seconds (`agent_stall_s`). Absent: 300.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_stall_s: Option<u64>,
    /// A developer round's input-token NOTICE POINT (`agent_token_budget`). Absent:
    /// 50,000,000. A round that passes it records one notice line and runs on: counted, not a
    /// ceiling, and never a reason to stop or to ask a person (261204).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_token_budget: Option<u64>,
    /// A developer round's turn notice point (`agent_turn_budget`). Absent: 300. Counted like
    /// the token one, and never a reason to stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_turn_budget: Option<u64>,
    #[serde(skip_deserializing, skip_serializing_if = "is_false")]
    pub disabled: bool,
}

impl WorkflowDef {
    /// Whether this workflow waits for approval at the landing.
    pub fn approves_landing(&self) -> bool {
        self.approve.as_deref() == Some("landing")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub id: String,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub run: Option<String>,
    /// A built-in verification tool: `builtin.no-secrets`, `builtin.frontmatter` or
    /// `builtin.ui-events`.
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub timeout: Option<u64>,
    #[serde(default)]
    pub runtime: Option<String>,
    /// The old `use = "builtin.tests"` spelling. Kept in the parsed shape so a project
    /// file that still carries it is refused by name rather than silently ignored.
    #[serde(default)]
    pub r#use: Option<String>,
    #[serde(skip_deserializing, skip_serializing_if = "is_false")]
    pub disabled: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Knowledge {
    pub id: String,
    pub path: String,
}

/// `[sessions]`: the defaults of a new session. `role = "<role id>"` is the role it uses when
/// the request names none; `permission = "read-only" | "workspace-write" | "full-access"` is
/// the permission its turns run under when the request names none (without it, the role's own
/// permission, else `workspace-write`: the sandbox as it is).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionsDef {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub bot_role: Option<String>,
    #[serde(default)]
    pub permission: Option<String>,
}

/// `[bots]`: the limits the subscription scheduler applies to every bot of this project.
/// Every field is optional and the defaults are the design's: eight subscriptions per
/// session, seven days of life, 40M tokens a day, three tasks running at once, and a bot may
/// not create a repeating subscription that fires more often than every five minutes.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct BotsDef {
    #[serde(default)]
    pub max_subscriptions: Option<u32>,
    #[serde(default)]
    pub expiry_days: Option<u32>,
    #[serde(default, rename = "daily_budget_tokens")]
    pub daily_budget_tokens_accepted_and_ignored: Option<u64>,
    #[serde(default)]
    pub max_running_tasks: Option<u32>,
    #[serde(default)]
    pub min_interval_s: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryAsKnowledge {
    pub repo: Option<String>,
    pub path: String,
}

/// The parsed file. Fields sandbar does not interpret yet (`roles`, `model`) are kept as-is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectFile {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub repositories: Vec<Repository>,
    #[serde(default)]
    pub workflows: std::collections::BTreeMap<String, WorkflowDef>,
    #[serde(default)]
    pub verifications: Vec<Verification>,
    #[serde(default)]
    pub roles: Value,
    #[serde(default)]
    pub sessions: Option<SessionsDef>,
    #[serde(default)]
    pub bots: Option<BotsDef>,
    #[serde(default)]
    pub knowledges: Vec<Knowledge>,
    #[serde(default)]
    pub history_as_knowledge: Option<HistoryAsKnowledge>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OverrideFile {
    pub file: String,
    pub repo: Option<String>,
    pub commit: Option<String>,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnknownBuiltin {
    pub kind: &'static str,
    pub id: String,
    pub name: String,
}

impl ProjectFile {
    pub fn unknown_workflow(&self, key: &str) -> Option<&WorkflowDef> {
        self.workflows.get(key).filter(|w| w.disabled)
    }

    pub fn unknown_builtins(&self) -> Vec<UnknownBuiltin> {
        let mut out: Vec<UnknownBuiltin> = self.workflows.iter().filter(|(_, w)| w.disabled).map(|(k, w)| UnknownBuiltin { kind: "workflow", id: k.clone(), name: w.definition.clone() }).collect();
        out.extend(self.verifications.iter().filter(|v| v.disabled).map(|v| UnknownBuiltin { kind: "verification", id: v.id.clone(), name: v.tool.clone().unwrap_or_default() }));
        out
    }

    pub fn unknown_verifications_for(&self, repos: &[String]) -> Vec<UnknownBuiltin> {
        self.verifications
            .iter()
            .filter(|v| v.disabled && v.repo.as_deref().is_none_or(|r| r.is_empty() || r == "*" || repos.iter().any(|x| x.as_str() == r)))
            .map(|v| UnknownBuiltin { kind: "verification", id: v.id.clone(), name: v.tool.clone().unwrap_or_default() })
            .collect()
    }

    pub fn unknown_warnings(&self, version: &str) -> Vec<String> {
        self.unknown_builtins().iter().map(|u| crate::builtin::unknown_warning(u.kind, &u.id, version)).collect()
    }
}

impl LoadedProject {
    pub fn warnings(&self) -> Vec<String> {
        self.project.unknown_warnings(crate::version())
    }
}

/// What the API returns for a project: the parsed file plus where it comes from.
#[derive(Debug, Clone, Serialize)]
pub struct LoadedProject {
    pub name: String,
    pub workspace: String,
    pub file: String,
    pub repo: String,
    /// Commit of that repository's checked-out HEAD: "the declaration is that commit".
    pub commit: String,
    pub branch: String,
    pub file_text: String,
    pub declaration: String,
    pub overrides: Vec<OverrideFile>,
    pub project: ProjectFile,
    #[serde(skip)]
    pub(crate) origins: BTreeMap<String, PathBuf>,
    #[serde(skip)]
    pub(crate) origin_files: BTreeMap<String, PathBuf>,
}

const HISTORY_PATH_KEY: &str = "history_as_knowledge.path";

impl LoadedProject {
    pub fn dir_of(&self, key: &str) -> PathBuf {
        self.origins
            .get(key)
            .cloned()
            .or_else(|| Path::new(&self.file).parent().map(Path::to_path_buf))
            .unwrap_or_default()
    }

    pub fn history_repo(&self) -> String {
        self.project
            .history_as_knowledge
            .as_ref()
            .and_then(|h| h.repo.clone())
            .or_else(|| self.repo_declaring(HISTORY_PATH_KEY))
            .unwrap_or_else(|| self.repo.clone())
    }

    fn repo_declaring(&self, key: &str) -> Option<String> {
        let rel = self.origins.get(key)?.strip_prefix(&self.workspace).ok()?;
        rel.components().next().and_then(|c| c.as_os_str().to_str()).map(str::to_owned)
    }
}

/// Parse and validate the text of a `sandbar.project` file.
pub fn parse_project(text: &str) -> Result<ProjectFile, Refusal> {
    let raw: toml::Value = toml::from_str(text).map_err(|e| refuse("project-file-parse", format!("not valid TOML: {e}")))?;
    parse_value(raw)
}

fn parse_value(raw: toml::Value) -> Result<ProjectFile, Refusal> {
    let obj = match raw {
        toml::Value::Table(obj) => obj,
        _ => return Err(refuse("project-file-parse", "top level is not a table")),
    };
    let mut p: ProjectFile = serde::Deserialize::deserialize(toml::Value::Table(obj))
        .map_err(|e| refuse("project-file-fields", format!("field missing or of the wrong type: {e}")))?;
    if p.version != 1 {
        return Err(refuse("project-file-version", format!("version is {}, sandbar reads version 1", p.version)));
    }
    if p.name.trim().is_empty() || !p.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
        return Err(refuse("project-file-name", format!("name {:?} must be non-empty and made of letters, digits, '-', '_', '.'", p.name)));
    }
    if p.repositories.is_empty() {
        return Err(refuse("project-file-repositories", "no [[repositories]] in the file"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for r in &p.repositories {
        if r.id.trim().is_empty() || r.id.contains('/') || r.id.contains("..") || r.id.starts_with('.') {
            return Err(refuse("project-file-repositories", format!("repository id {:?} must be a plain directory name", r.id)));
        }
        if !seen.insert(r.id.clone()) {
            return Err(refuse("project-file-repositories", format!("repository id {:?} declared twice", r.id)));
        }
        if r.branch.trim().is_empty() {
            return Err(refuse("project-file-repositories", format!("repository {:?} has no branch", r.id)));
        }
        if r.mode != "fast-forward" && r.mode != "merge-request" {
            return Err(refuse("project-file-repositories", format!("repository {:?} mode {:?} is not fast-forward or merge-request", r.id, r.mode)));
        }
    }
    let repo_ids: std::collections::BTreeSet<&str> = p.repositories.iter().map(|r| r.id.as_str()).collect();
    for (k, w) in p.workflows.iter_mut() {
        if w.definition.trim().is_empty() {
            return Err(refuse("project-file-workflows", format!("workflows.{k} has no definition")));
        }
        w.disabled = w.definition.starts_with("builtin.") && !known_workflow(&w.definition);
        if w.disabled {
            continue;
        }
        if let Some(a) = &w.approve {
            if !APPROVAL_POINTS.contains(&a.as_str()) {
                return Err(refuse("project-file-workflows", format!("workflows.{k} approve = {:?} is not an approval point sandbar knows; the approval points are {}", a, APPROVAL_POINTS.iter().map(|p| format!("\"{p}\"")).collect::<Vec<_>>().join(", "))));
            }
        }
        if let Some(limit) = w.rework_limit {
            if limit < 0 {
                return Err(refuse("project-file-workflows", format!("workflows.{k} rework_limit = {limit} must be zero or more (the default is {})", crate::types::DEFAULT_REWORK_LIMIT)));
            }
        }
        // The cost thresholds keep their names and stay positive numbers: they are the notice
        // points a round records its cost against, not ceilings (261204).
        let positive = [
            ("review_timeout", w.review_timeout, "a timeout is a positive number of seconds"),
            ("agent_timeout", w.agent_timeout, "a timeout is a positive number of seconds"),
            ("review_stall_s", w.review_stall_s, "a stall window is a positive number of seconds"),
            ("agent_stall_s", w.agent_stall_s, "a stall window is a positive number of seconds"),
            ("review_token_budget", w.review_token_budget, "a notice threshold is a positive number of tokens"),
            ("agent_token_budget", w.agent_token_budget, "a notice threshold is a positive number of tokens"),
            ("review_turn_budget", w.review_turn_budget, "a notice threshold is a positive number of turns"),
            ("agent_turn_budget", w.agent_turn_budget, "a notice threshold is a positive number of turns"),
        ];
        for (name, value, what) in positive {
            if value == Some(0) {
                return Err(refuse("project-file-workflows", format!("workflows.{k} {name} = 0; {what}")));
            }
        }
    }
    for v in p.verifications.iter_mut() {
        if v.id.trim().is_empty() {
            return Err(refuse("project-file-verifications", "a verification has no id"));
        }
        if let Some(u) = &v.r#use {
            return Err(refuse("project-file-verifications", format!("verification {:?} uses use = {:?}; an item is either run = \"...\" or tool = \"builtin.<name>\"", v.id, u)));
        }
        match (&v.run, &v.tool) {
            (Some(r), None) if !r.trim().is_empty() => {}
            (None, Some(t)) => {
                if !crate::builtin::is_builtin(t) {
                    if !t.starts_with("builtin.") {
                        return Err(refuse("project-file-verifications", format!("verification {:?} names built-in tool {:?}; the built-in tools are {}", v.id, t, crate::builtin::BUILTIN_TOOLS.join(", "))));
                    }
                    v.disabled = true;
                }
            }
            (Some(_), Some(_)) => return Err(refuse("project-file-verifications", format!("verification {:?} has both run and tool; an item is exactly one of the two", v.id))),
            (Some(_), None) => return Err(refuse("project-file-verifications", format!("verification {:?} has an empty run command", v.id))),
            (None, None) => return Err(refuse("project-file-verifications", format!("verification {:?} has neither run nor tool", v.id))),
        }
        if let Some(repo) = &v.repo {
            if repo != "*" && !repo_ids.contains(repo.as_str()) {
                return Err(refuse("project-file-verifications", format!("verification {:?} names repository {:?} which is not declared (use \"*\" for every changed repository)", v.id, repo)));
            }
        }
        if v.timeout == Some(0) {
            return Err(refuse("project-file-verifications", format!("verification {:?} has timeout = 0; a timeout is a positive number of seconds", v.id)));
        }
        if let Some(runtime) = v.runtime.as_deref().map(str::trim).map(str::to_owned) {
            v.runtime = Some(runtime.clone());
            if runtime == "container" {
                return Err(refuse("project-file-verifications", format!("verification {:?} declares runtime = \"container\": sandbar no longer runs a container step (docker is gone), so a command runs on the host; declare runtime = \"host\" or leave the key out", v.id)));
            }
            if !crate::types::RUNTIMES.contains(&runtime.as_str()) {
                return Err(refuse("project-file-verifications", format!("verification {:?} names runtime {:?}; an item runs on the host ({}), or names no runtime at all", v.id, runtime, crate::types::RUNTIMES.join(" | "))));
            }
            if v.tool.is_some() {
                return Err(refuse("project-file-verifications", format!("verification {:?} names a built-in tool and a runtime; a tool runs in the control plane, so only a command item may name one", v.id)));
            }
        }
        if v.description.as_deref().is_some_and(|d| d.trim().is_empty()) {
            return Err(refuse("project-file-verifications", format!("verification {:?} has an empty description; it must say what the check rejects, or the key must be absent", v.id)));
        }
        if v.note.as_deref().is_some_and(|n| n.trim().is_empty()) {
            return Err(refuse("project-file-verifications", format!("verification {:?} has an empty note; it must say how this project applies the check, or the key must be absent", v.id)));
        }
        let is_tool = v.tool.as_deref().map(str::trim).is_some_and(|t| !t.is_empty());
        if is_tool && v.description.is_some() {
            return Err(refuse(
                "project-file-verifications",
                format!("verification {:?} names a built-in tool and carries a description; the tool generates its description from the rules it enforces, so the declaration may add a note beside it, never the rule", v.id),
            ));
        }
        if !is_tool && v.note.is_some() {
            return Err(refuse(
                "project-file-verifications",
                format!("verification {:?} is a check this project declares for itself; what it rejects is its description, and a note belongs beside a built-in tool", v.id),
            ));
        }
        if let (Some(tool), Some(note)) = (v.tool.as_deref().map(str::trim).filter(|t| !t.is_empty()), v.note.as_deref()) {
            if let Some(sentence) = crate::checks::restates_the_rule(tool, note) {
                return Err(refuse(
                    "project-file-verifications",
                    format!("verification {:?} carries a note that restates the rule of {tool} ({sentence:?}); a note says how this project applies the check, never what it rejects", v.id),
                ));
            }
        }
    }
    for k in &p.knowledges {
        if k.id.trim().is_empty() || k.path.trim().is_empty() {
            return Err(refuse("project-file-knowledges", "a knowledge entry has no id or no path"));
        }
    }
    crate::roles::validate_roles(&p.roles, None)?;
    if let Some(permission) = p.sessions.as_ref().and_then(|s| s.permission.as_deref()) {
        let permission = permission.trim();
        if !crate::roles::SESSION_PERMISSIONS.contains(&permission) {
            return Err(refuse("project-file-sessions", format!("sessions permission is {permission:?}; it must be one of {}", crate::roles::SESSION_PERMISSIONS.join(", "))));
        }
    }
    if let Some(bot_role) = p.sessions.as_ref().and_then(|s| s.bot_role.as_deref()) {
        if bot_role.trim().is_empty() {
            return Err(refuse("project-file-sessions", "sessions bot_role is empty; it must name the role a bot is created with"));
        }
    }
    if let Some(b) = &p.bots {
        // The limits are numbers of subscriptions/days/tokens/tasks/seconds; a zero would
        // make the guard mean "never" rather than "the default", so every one is refused.
        let positive = [
            ("max_subscriptions", b.max_subscriptions.map(u64::from), "a subscription limit is one or more"),
            ("expiry_days", b.expiry_days.map(u64::from), "a subscription lifetime is one day or more"),
            ("max_running_tasks", b.max_running_tasks.map(u64::from), "a concurrency limit is one task or more"),
            ("min_interval_s", b.min_interval_s, "a minimum interval is one second or more"),
        ];
        for (name, value, what) in positive {
            if value == Some(0) {
                return Err(refuse("project-file-bots", format!("bots {name} = 0; {what}")));
            }
        }
    }
    if let Some(h) = &p.history_as_knowledge {
        if let Some(r) = &h.repo {
            // The history repository may be a declared code repository or another repository
            // checked out in the workspace under its own name (a knowledge repo gets no
            // worktree and is never landed on).
            if r.is_empty() || r.contains('/') || r.contains('\\') || r == "." || r == ".." {
                return Err(refuse("project-file-history", format!("history_as_knowledge.repo {:?} must be a directory name in the workspace", r)));
            }
        }
        if h.path.trim().is_empty() {
            return Err(refuse("project-file-history", "history_as_knowledge.path is empty"));
        }
        // The path is relative to the repository it names, so the joined path
        // (`<repo>/<path>`) must stay inside that repository: an absolute path or one that
        // climbs out with `..` would put the history somewhere else (and the close would
        // refuse it after the landing, which is the loss 261203-Uvhy).
        let joined = Path::new("repo").join(h.path.trim());
        if joined.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_))) {
            return Err(refuse(
                "project-file-history",
                format!("history_as_knowledge.path {:?} does not stay inside the repository: the path is relative to the repository directory (for example path = \"history\")", h.path),
            ));
        }
    }
    Ok(p)
}

/// Verification item ids declared for one repository. An item is evidence for its own
/// repository only: a task changes several repositories, and each one lands on its own tree.
pub fn verification_ids_for(verifications: &[(String, String, String)], repo: &str) -> Vec<String> {
    verifications.iter().filter(|(_, r, _)| r == repo || r == "*").map(|(id, ..)| id.clone()).collect()
}

/// The repository a relative path (relative to the real file) lives in, if any.
pub fn repo_of_relative<'a>(project: &'a ProjectFile, rel: &str) -> Option<&'a Repository> {
    let first = rel.split(['/', std::path::MAIN_SEPARATOR]).next()?;
    project.repositories.iter().find(|r| r.id == first)
}

const TWO_SHAPES: &str = "a workspace root's sandbar.project is either a link into one of the repositories (ln -s <repo>/sandbar.project sandbar.project), or a real file with include = [\"<repo>/sandbar.project\", ...] and, optionally, a role's model and fallback chain ([roles.<id>] model = \"...\", fallback = [\"...\"])";

const ROOT_FILE_RULE: &str = "a file outside a repository may only set a role's model and its fallback chain ([roles.<id>] model, thinking, and fallback): it is untracked and unreviewed, and letting it narrow checks or widen a sandbox would be a way around the rules that bind everyone";

struct Source {
    path: PathBuf,
    shown: String,
    text: String,
    keys: Vec<String>,
    repo: Option<String>,
}

struct RootFile {
    includes: Vec<String>,
    roles: Option<toml::Table>,
}

fn shown(ws: &Path, path: &Path) -> String {
    match path.strip_prefix(ws) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

fn repo_of(ws: &Path, real: &Path) -> Option<String> {
    let rel = real.strip_prefix(ws).ok()?;
    rel.components().next().and_then(|c| c.as_os_str().to_str()).map(str::to_owned)
}

fn dotted(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}

fn record_keys(value: &toml::Value, path: &str, keys: &mut Vec<String>, origins: &mut BTreeMap<String, PathBuf>, origin_files: &mut BTreeMap<String, PathBuf>, dir: &Path, file: &Path) {
    match value {
        toml::Value::Table(t) if !t.is_empty() => {
            for (k, v) in t {
                record_keys(v, &dotted(path, k), keys, origins, origin_files, dir, file);
            }
        }
        _ => {
            keys.push(path.to_owned());
            origins.insert(path.to_owned(), dir.to_path_buf());
            origin_files.insert(path.to_owned(), file.to_path_buf());
        }
    }
}

fn merge_into(base: &mut toml::Value, over: &toml::Value, prefix: &str, keys: &mut Vec<String>, origins: &mut BTreeMap<String, PathBuf>, origin_files: &mut BTreeMap<String, PathBuf>, dir: &Path, file: &Path) {
    if let (Some(b), Some(o)) = (base.as_table_mut(), over.as_table()) {
        for (k, v) in o {
            let path = dotted(prefix, k);
            match b.get_mut(k) {
                Some(existing) => merge_into(existing, v, &path, keys, origins, origin_files, dir, file),
                None => {
                    record_keys(v, &path, keys, origins, origin_files, dir, file);
                    b.insert(k.clone(), v.clone());
                }
            }
        }
        return;
    }
    record_keys(over, prefix, keys, origins, origin_files, dir, file);
    *base = over.clone();
}

fn read_declaration(real: &Path, name: Option<&str>) -> Result<(String, toml::Table), Refusal> {
    let lead = |what: String| match name {
        Some(n) => format!("{n}: {what}"),
        None => what,
    };
    let text = std::fs::read_to_string(real).map_err(|e| refuse("project-file-read", format!("cannot read {}: {e}", real.display())))?;
    let raw: toml::Value = toml::from_str(&text).map_err(|e| refuse("project-file-parse", lead(format!("not valid TOML: {e}"))))?;
    let table = match raw {
        toml::Value::Table(table) => table,
        _ => return Err(refuse("project-file-parse", lead("top level is not a table".to_owned()))),
    };
    if table.contains_key("include") {
        return Err(refuse(
            "project-include",
            format!(
                "{} carries include; only the workspace root's own sandbar.project includes files, and the files it names carry none (the chain is one level deep)",
                name.unwrap_or("the linked project file")
            ),
        ));
    }
    Ok((text, table))
}

fn parse_root_file(text: &str) -> Result<RootFile, Refusal> {
    let raw: toml::Value = toml::from_str(text).map_err(|e| refuse("project-file-parse", format!("sandbar.project (the workspace root's own file): not valid TOML: {e}")))?;
    let table = match raw {
        toml::Value::Table(table) => table,
        _ => return Err(refuse("project-file-parse", "sandbar.project (the workspace root's own file): top level is not a table")),
    };
    let Some(include) = table.get("include") else {
        return Err(refuse(
            "project-link",
            format!("sandbar.project is a real file without include ({TWO_SHAPES})"),
        ));
    };
    let mut includes = Vec::new();
    match include {
        toml::Value::Array(items) => {
            for item in items {
                let Some(entry) = item.as_str().map(str::trim).filter(|p| !p.is_empty()) else {
                    return Err(refuse("project-include", format!("include entry {item} is not a non-empty path (for example \"knowledge/sandbar.project\")")));
                };
                includes.push(entry.to_owned());
            }
        }
        other => {
            return Err(refuse(
                "project-include",
                format!("include is {other}; it is an array of paths relative to the workspace root, at least one (for example [\"knowledge/sandbar.project\"])"),
            ));
        }
    }
    if includes.is_empty() {
        return Err(refuse("project-include", "include names no file; it needs at least one (for example [\"knowledge/sandbar.project\"])"));
    }
    let mut roles = None;
    for (key, value) in &table {
        match key.as_str() {
            "include" => {}
            "roles" => {
                let Some(entries) = value.as_table() else {
                    return Err(refuse("project-override", format!("roles must be a table of [roles.<id>] entries; {ROOT_FILE_RULE}")));
                };
                for (id, entry) in entries {
                    let Some(fields) = entry.as_table() else {
                        return Err(refuse("project-override", format!("roles.{id} must be a table with model (and thinking, fallback); {ROOT_FILE_RULE}")));
                    };
                    if !fields.contains_key("model") {
                        return Err(refuse("project-override", format!("roles.{id} sets no model; {ROOT_FILE_RULE}")));
                    }
                    for (field, v) in fields {
                        match field.as_str() {
                            "model" => {
                                if v.as_str().map(str::trim).filter(|m| !m.is_empty()).is_none() {
                                    return Err(refuse("project-override", format!("roles.{id}.model must be a non-empty model id")));
                                }
                            }
                            "thinking" => {
                                if !v.is_str() {
                                    return Err(refuse("project-override", format!("roles.{id}.thinking must be a thinking level (off, minimal, low, medium, high, xhigh, max)")));
                                }
                            }
                            "fallback" => {
                                let Some(routes) = v.as_array() else {
                                    return Err(refuse("project-override", format!("roles.{id}.fallback must be an ordered list of at most {} route names, for example [\"deepseek-v4-flash\"]", crate::fallback::MAX_FALLBACK)));
                                };
                                if routes.len() > crate::fallback::MAX_FALLBACK {
                                    return Err(refuse("project-override", format!("roles.{id}.fallback has {} entries; it is an ordered list of at most {}", routes.len(), crate::fallback::MAX_FALLBACK)));
                                }
                                if routes.iter().any(|r| r.as_str().is_none_or(|r| r.trim().is_empty())) {
                                    return Err(refuse("project-override", format!("roles.{id}.fallback must name a non-empty route on every entry")));
                                }
                            }
                            other => {
                                return Err(refuse("project-override", format!("roles.{id}.{other} is not allowed here; {ROOT_FILE_RULE}")));
                            }
                        }
                    }
                }
                roles = Some(entries.clone());
            }
            other => {
                return Err(refuse("project-override", format!("{other} is not allowed here; {ROOT_FILE_RULE}")));
            }
        }
    }
    Ok(RootFile { includes, roles })
}

fn resolve_include(ws: &Path, dir: &Path, entry: &str, seen: &BTreeMap<PathBuf, String>) -> Result<PathBuf, Refusal> {
    if Path::new(entry).is_absolute() {
        return Err(refuse(
            "project-include",
            format!("include entry {entry:?} is an absolute path; an entry is relative to the workspace root, where the root file sits (for example \"knowledge/sandbar.project\")"),
        ));
    }
    let full = dir.join(entry);
    let real = full.canonicalize().map_err(|e| refuse("project-include", format!("include entry {entry:?} does not exist ({}): {e}", full.display())))?;
    if !real.starts_with(ws) {
        return Err(refuse("project-include", format!("include entry {entry:?} resolves to {}, which is outside the workspace {}", real.display(), ws.display())));
    }
    if !real.is_file() {
        return Err(refuse("project-include", format!("include entry {entry:?} is not a file: {}", real.display())));
    }
    if let Some(first) = seen.get(&real) {
        return Err(refuse("project-include", format!("include entry {entry:?} names {} a second time (already included as {first:?})", shown(ws, &real))));
    }
    Ok(real)
}

pub fn load_workspace(workspace: &Path) -> Result<LoadedProject, Refusal> {
    let ws = workspace.canonicalize().map_err(|e| refuse("workspace", format!("{} does not exist: {e}", workspace.display())))?;
    let root = ws.join("sandbar.project");
    let meta = std::fs::symlink_metadata(&root).map_err(|e| {
        refuse(
            "project-link",
            format!("{} is missing ({TWO_SHAPES}): {e}", root.display()),
        )
    })?;
    let is_link = meta.file_type().is_symlink();
    if !is_link && !meta.is_file() {
        return Err(refuse("project-link", format!("{} is neither a link nor a file", root.display())));
    }
    let mut merged: toml::Value = toml::Value::Table(Default::default());
    let mut origins = BTreeMap::new();
    let mut origin_files = BTreeMap::new();
    let mut sources: Vec<Source> = Vec::new();
    if is_link {
        let target = std::fs::read_link(&root).map_err(|e| refuse("project-link", format!("cannot read the link: {e}")))?;
        let pointed = if target.is_absolute() { target.clone() } else { ws.join(&target) };
        let real = pointed.canonicalize().map_err(|e| refuse("project-link", format!("the link points at {} which does not exist (dangling link): {e}", target.display())))?;
        if !real.starts_with(&ws) {
            return Err(refuse("project-link", format!("the link points outside the workspace: {}", real.display())));
        }
        if !real.is_file() {
            return Err(refuse("project-link", format!("the link does not point at a file: {}", real.display())));
        }
        let (text, table) = read_declaration(&real, None)?;
        let mut keys = Vec::new();
        merge_into(&mut merged, &toml::Value::Table(table), "", &mut keys, &mut origins, &mut origin_files, real.parent().unwrap_or(&ws), &real);
        sources.push(Source { path: real.clone(), shown: shown(&ws, &real), text, keys, repo: repo_of(&ws, &real) });
    } else {
        let text = std::fs::read_to_string(&root).map_err(|e| refuse("project-file-read", format!("cannot read {}: {e}", root.display())))?;
        let file = parse_root_file(&text)?;
        let mut seen: BTreeMap<PathBuf, String> = BTreeMap::new();
        for entry in &file.includes {
            let real = resolve_include(&ws, &ws, entry, &seen)?;
            let name = shown(&ws, &real);
            let (text, table) = read_declaration(&real, Some(&name))?;
            let mut keys = Vec::new();
            merge_into(&mut merged, &toml::Value::Table(table), "", &mut keys, &mut origins, &mut origin_files, real.parent().unwrap_or(&ws), &real);
            sources.push(Source { path: real.clone(), shown: name, text, keys, repo: repo_of(&ws, &real) });
            seen.insert(real, entry.clone());
        }
        let mut keys = Vec::new();
        if let Some(roles) = &file.roles {
            let declared_value = merged.get("roles");
            let declared: toml::Table = declared_value.and_then(toml::Value::as_table).cloned().unwrap_or_default();
            let declared_is_table = declared_value.is_none_or(toml::Value::is_table);
            for id in roles.keys() {
                if !declared_is_table || (!declared.contains_key(id) && !crate::roles::is_builtin_role(id)) {
                    let known: Vec<&str> = declared.keys().map(String::as_str).collect();
                    return Err(refuse(
                        "project-override",
                        format!("roles.{id} is not declared by the included files; the roles are {}", if known.is_empty() { "none".to_owned() } else { known.join(", ") }),
                    ));
                }
            }
            let mut own = toml::Table::new();
            own.insert("roles".to_owned(), toml::Value::Table(roles.clone()));
            merge_into(&mut merged, &toml::Value::Table(own), "", &mut keys, &mut origins, &mut origin_files, &ws, &root);
        }
        sources.push(Source { path: root.clone(), shown: "sandbar.project".into(), text, keys, repo: None });
    }
    let base = &sources[0];
    let base_repo = base.repo.clone().unwrap_or_default();
    let base_dir = base.path.parent().map(Path::to_path_buf).unwrap_or_else(|| ws.clone());
    let project = parse_value(merged)?;
    let declaration = sources
        .iter()
        .filter(|s| s.repo.is_some())
        .map(|s| format!("{}\u{1e}{}\u{1e}", s.shown, s.text))
        .collect::<String>();
    let repo_ids: Vec<&str> = project.repositories.iter().map(|r| r.id.as_str()).collect();
    if is_link {
        if !repo_ids.contains(&base_repo.as_str()) {
            return Err(refuse("project-link", format!("the file lives in directory {:?} which is not a declared repository", base_repo)));
        }
    } else {
        for s in &sources[..sources.len() - 1] {
            if s.repo.as_deref().is_some_and(|r| repo_ids.contains(&r)) {
                continue;
            }
            let lives = if s.path.parent() == Some(ws.as_path()) {
                "at the workspace root, which is no repository".to_owned()
            } else {
                format!("in directory {:?}, which is not a declared repository", s.repo.clone().unwrap_or_default())
            };
            return Err(refuse("project-include", format!("include file {} lives {lives} (the declared repositories are {})", s.shown, repo_ids.join(", "))));
        }
    }
    crate::roles::validate_roles_in(&project.roles, &|id| Some(origins.get(&format!("roles.{id}.prompt")).cloned().unwrap_or_else(|| base_dir.clone())))?;
    let mut gits = BTreeMap::new();
    for r in &project.repositories {
        let dir = ws.join(&r.id);
        if !dir.is_dir() {
            return Err(refuse("repository-checkout", format!("repository {:?} is not checked out at {}", r.id, dir.display())));
        }
        let head = crate::git_reads::refs_text(&dir, &["rev-parse", "--verify", "HEAD"], || git(&dir, &["rev-parse", "--verify", "HEAD"]))
            .map_err(|e| refuse("repository-git", format!("repository {:?} at {} is not a git repository or has no commits: {e}", r.id, dir.display())))?;
        let branch = crate::git_reads::refs_text(&dir, &["rev-parse", "--abbrev-ref", "HEAD"], || git(&dir, &["rev-parse", "--abbrev-ref", "HEAD"])).unwrap_or_default();
        gits.insert(r.id.clone(), (head, branch));
    }
    let (commit, branch) = gits.get(&base_repo).cloned().unwrap_or_default();
    let loaded = LoadedProject {
        name: project.name.clone(),
        workspace: ws.to_string_lossy().into_owned(),
        file: base.path.to_string_lossy().into_owned(),
        repo: base_repo,
        commit,
        branch,
        file_text: sources[0].text.clone(),
        declaration,
        overrides: sources[1..]
            .iter()
            .map(|s| OverrideFile {
                file: s.path.to_string_lossy().into_owned(),
                repo: s.repo.clone(),
                commit: s.repo.as_ref().and_then(|r| gits.get(r)).map(|(head, _)| head.clone()),
                keys: s.keys.clone(),
            })
            .collect(),
        project,
        origins,
        origin_files,
    };
    if loaded.project.history_as_knowledge.is_some() {
        let hr = loaded.history_repo();
        if !loaded.project.repositories.iter().any(|r| r.id == hr) {
            let dir = ws.join(&hr);
            if crate::git_reads::refs_text(&dir, &["rev-parse", "--verify", "HEAD"], || git(&dir, &["rev-parse", "--verify", "HEAD"])).is_err() {
                return Err(refuse("history-repository", format!("history_as_knowledge.repo {:?} is not a git repository with commits at {}", hr, dir.display())));
            }
        }
    }
    Ok(loaded)
}

pub fn require_descriptions(project: &ProjectFile) -> Result<(), Refusal> {
    let missing: Vec<&str> = project
        .verifications
        .iter()
        .filter(|v| v.tool.as_deref().map(str::trim).is_none_or(str::is_empty) && v.description.is_none())
        .map(|v| v.id.as_str())
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let names = missing.iter().map(|id| format!("{id:?}")).collect::<Vec<_>>().join(", ");
    let (subject, verb) = if missing.len() == 1 { ("verification", "declares") } else { ("verifications", "declare") };
    Err(refuse(
        "project-file-verifications",
        format!("{subject} {names} {verb} no description; a check the project declares for itself must say what it rejects beside it (description = \"...\"), so that an agent knows before it writes"),
    ))
}

pub fn admit(store: &crate::store::Store, loaded: &LoadedProject) -> Result<(), Refusal> {
    let remembered = store.project_declaration(&loaded.name).map_err(|e| refuse("store", e.to_string()))?;
    match remembered.as_deref() {
        Some(text) if text == loaded.declaration => return Ok(()),
        Some(_) => require_descriptions(&loaded.project)?,
        None => {}
    }
    store.set_project_declaration(&loaded.name, Some(&loaded.declaration)).map_err(|e| refuse("store", e.to_string()))
}

pub fn admit_registration(store: &crate::store::Store, loaded: &LoadedProject) -> Result<(), Refusal> {
    let known = store.project(&loaded.name).map_err(|e| refuse("store", e.to_string()))?.is_some();
    if !known {
        require_descriptions(&loaded.project)?;
    }
    store.upsert_project(&loaded.name, &loaded.workspace).map_err(|e| refuse("store", e.to_string()))?;
    admit(store, loaded)
}

/// Run git in a repository; the error carries git's own stderr (no secrets are ever involved).
// `git` and `git_raw` moved with the agent runtime, which reads HEAD and commits a round;
// they live in `sandbar_agent::git` and are re-exported here under their old paths.
pub use sandbar_agent::git::{git, git_raw};

/// Git for a landing: the worker's GIT_* variables cannot leak into a read or a ref update.
pub fn git_clean(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = git_clean_env_bytes(dir, &[], args)?;
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}

pub fn git_clean_env_bytes(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let mut cmd = std::process::Command::new("git");
    cmd.args(["-c", &format!("safe.directory={}", dir.display()), "-c", "commit.gpgsign=false", "-C", &dir.to_string_lossy()]).args(args);
    cmd.env_clear();
    for k in ["PATH", "HOME", "LANG"] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.envs(env.iter().copied());
    let out = cmd.output().context("cannot run git")?;
    if !out.status.success() {
        bail!("git {} in {} exited {}: {}", args.join(" "), dir.display(), out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}


pub fn workspace_of(project: &ProjectFile, dir: &Path) -> PathBuf {
    dir.join(&project.name)
}

/// Git operations that are under way in a checkout (a rebase, a merge, a cherry-pick,
/// a revert): the name of the first one found, or `None` when the checkout is quiet.
pub fn operation_in_progress(dir: &Path) -> Option<&'static str> {
    [("rebase-merge", "rebase"), ("rebase-apply", "rebase"), ("MERGE_HEAD", "merge"), ("CHERRY_PICK_HEAD", "cherry-pick"), ("REVERT_HEAD", "revert")]
        .iter()
        .find(|(n, _)| dir.join(".git").join(n).exists())
        .map(|(_, what)| *what)
}

/// Paths under the workspace: reject absolute paths and anything escaping it.
pub fn relative_under_workspace(ws: &Path, p: &str) -> Result<PathBuf, Refusal> {
    let pb = PathBuf::from(p);
    if pb.is_absolute() || p.is_empty() {
        return Err(refuse("spec-files", format!("{p:?} is not a relative path under the workspace")));
    }
    let mut clean = PathBuf::new();
    for c in pb.components() {
        match c {
            std::path::Component::Normal(s) => clean.push(s),
            std::path::Component::CurDir => {}
            _ => return Err(refuse("spec-files", format!("{p:?} contains '..' or a prefix; it must be a relative path under the workspace"))),
        }
    }
    let _ = ws;
    Ok(clean)
}

#[cfg(test)]
mod tests;
