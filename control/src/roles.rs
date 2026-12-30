//! Project roles: the one source of who does what, for tasks and sessions.
//!
//! A role declares its `agent`, `model`, `permission` and (optionally) the file its `prompt`
//! names. When the prompt is omitted, a role with one of sandbar's default ids gets the
//! default prompt compiled into this crate; any other id must name a file. The project loader
//! validates every entry, and the API refuses an unknown role by name.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::project::{LoadedProject, ProjectFile, Refusal};

/// The agents the control plane knows. A role's `agent` must be one of these.
pub const AGENTS: &[&str] = &["pi"];
// The permissions a role may declare are the sandbox's vocabulary, so the constant lives in
// the agent crate (`sandbar_agent::types::PERMISSIONS`) and is re-exported here.
pub use sandbar_agent::types::PERMISSIONS;
/// A session's own permission vocabulary (it adds `full-access`); the project file's
/// `[sessions] permission` is checked against it.
pub use sandbar_agent::types::SESSION_PERMISSIONS;
/// The role a quickdev task runs as. Tasks are work for a developer; sessions choose their
/// own role (the request's, else the project's `[sessions] role`).
pub const TASK_ROLE: &str = "developer";
pub const DEFAULT_BOT_ROLE: &str = "bot";

pub fn declared_bot_role(project: &ProjectFile) -> Option<&str> {
    project.sessions.as_ref().and_then(|s| s.bot_role.as_deref()).map(str::trim).filter(|r| !r.is_empty())
}

pub fn bot_role_id(project: &ProjectFile) -> &str {
    declared_bot_role(project).unwrap_or(DEFAULT_BOT_ROLE)
}

pub fn role_purpose(role_id: &str) -> &'static str {
    match role_id {
        "developer" => "a task's implementer, working one task in that task's checkout",
        "reviewer" => "a task's reviewer, a read-only sandbox judging a task's change",
        "assistant" => "a person's chat, the conversational role with no task discipline",
        "bot" => "the bot role",
        _ => "not a bot's role",
    }
}

pub fn not_bot_role(project: &ProjectFile, role_id: &str) -> String {
    let bot_role = bot_role_id(project);
    format!(
        "role {role_id:?} is not this project's bot role: a bot decides, opens, signs and lands its own tasks as itself, so it is created as {bot_role:?}; {role_id:?} is {}. Set [sessions] bot_role in the project file to name the role a bot is created with",
        role_purpose(role_id)
    )
}

// The default prompts moved with the agent runtime, which is what hands them to a model:
// they live in `sandbar_agent::prompts` (the files are in `agent/roles/default/`) and are
// re-exported here for the project-file validation that stays in this module.
pub use sandbar_agent::prompts::{DEFAULT_ASSISTANT_PROMPT, DEFAULT_BOT_PROMPT, DEFAULT_DEVELOPER_PROMPT, DEFAULT_REVIEWER_PROMPT, default_prompt};

/// The role as the control plane uses it: values are resolved and the prompt is text, not a
/// path. `prompt` is always present after resolution (a project file's own text, or the
/// default for the role id).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RoleSpec {
    pub id: String,
    pub prompt: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub fallback: Vec<String>,
    /// The thinking level the role's model is pinned to, when the project declares one.
    #[serde(default)]
    pub thinking: Option<String>,
    pub permission: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
}

pub const BUILTIN_ROLE_IDS: &[&str] = &["assistant", "bot", "developer", "reviewer"];

pub fn is_builtin_role(role_id: &str) -> bool {
    BUILTIN_ROLE_IDS.contains(&role_id)
}

pub fn builtin_role(role_id: &str) -> Option<RoleSpec> {
    if !is_builtin_role(role_id) {
        return None;
    }
    let prompt = default_prompt(role_id)?;
    Some(RoleSpec {
        id: role_id.to_owned(),
        prompt: Some(prompt.to_owned()),
        model: None,
        fallback: Vec::new(),
        thinking: None,
        permission: Some("workspace-write".into()),
        agent: Some("pi".into()),
    })
}

fn role_refusal(reason: impl Into<String>) -> Refusal {
    Refusal { check: "project-file-roles", reason: reason.into() }
}

fn field<'a>(entry: &'a serde_json::Map<String, Value>, name: &str) -> Option<&'a Value> {
    entry.get(name)
}

fn display(v: &Value) -> String {
    match v {
        Value::String(s) => format!("{s:?}"),
        other => other.to_string(),
    }
}

/// Validate the `roles` table of a parsed project. `base` is the project file's directory:
/// when given, a named prompt must exist there and be a file. The agent, permission, model
/// and prompt rules are checked even without a base (parse-only callers), and every refusal
/// names the role and the field.
pub fn validate_roles(roles: &Value, base: Option<&Path>) -> Result<(), Refusal> {
    validate_roles_in(roles, &|_| base.map(Path::to_path_buf))
}

pub(crate) fn validate_roles_in(roles: &Value, base_of: &dyn Fn(&str) -> Option<PathBuf>) -> Result<(), Refusal> {
    if roles.is_null() {
        return Ok(());
    }
    let table = roles
        .as_object()
        .ok_or_else(|| role_refusal("roles must be a table of [roles.<id>] entries"))?;
    for (id, raw) in table {
        if id.trim().is_empty() {
            return Err(role_refusal("a role has an empty id"));
        }
        let entry = raw
            .as_object()
            .ok_or_else(|| role_refusal(format!("role {id:?} field entry must be a table with agent, model and permission")))?;
        let base = base_of(id);

        match field(entry, "agent") {
            Some(Value::String(a)) if !a.trim().is_empty() => {
                if !AGENTS.contains(&a.as_str()) {
                    return Err(role_refusal(format!(
                        "role {id:?} field agent is {:?}; the known agents are {}",
                        a,
                        AGENTS.join(", ")
                    )));
                }
            }
            Some(v) => {
                return Err(role_refusal(format!(
                    "role {id:?} field agent is {}; it must be one of {}",
                    display(v),
                    AGENTS.join(", ")
                )));
            }
            None => {
                if !is_builtin_role(id) {
                    return Err(role_refusal(format!(
                        "role {id:?} field agent is missing; it must be one of {}",
                        AGENTS.join(", ")
                    )));
                }
            }
        }

        match field(entry, "permission") {
            Some(Value::String(p)) if !p.trim().is_empty() => {
                if !PERMISSIONS.contains(&p.as_str()) {
                    return Err(role_refusal(format!(
                        "role {id:?} field permission is {:?}; it must be one of {}",
                        p,
                        PERMISSIONS.join(", ")
                    )));
                }
            }
            Some(v) => {
                return Err(role_refusal(format!(
                    "role {id:?} field permission is {}; it must be one of {}",
                    display(v),
                    PERMISSIONS.join(", ")
                )));
            }
            None => {
                if !is_builtin_role(id) {
                    return Err(role_refusal(format!(
                        "role {id:?} field permission is missing; it must be one of {}",
                        PERMISSIONS.join(", ")
                    )));
                }
            }
        }

        match field(entry, "model") {
            Some(Value::String(m)) if !m.trim().is_empty() => {}
            Some(v) => {
                return Err(role_refusal(format!(
                    "role {id:?} field model is {}; it must be a non-empty model id",
                    display(v)
                )));
            }
            None => {
                if !is_builtin_role(id) {
                    return Err(role_refusal(format!(
                        "role {id:?} field model is missing; it must be a non-empty model id"
                    )));
                }
            }
        }

        if let Some(v) = field(entry, "fallback") {
            match v {
                Value::Array(items) => {
                    if items.len() > crate::fallback::MAX_FALLBACK {
                        return Err(role_refusal(format!(
                            "role {id:?} field fallback has {} entries; it is an ordered list of at most {} route names",
                            items.len(),
                            crate::fallback::MAX_FALLBACK
                        )));
                    }
                    for (at, item) in items.iter().enumerate() {
                        match item {
                            Value::String(route) if !route.trim().is_empty() => {}
                            other => {
                                return Err(role_refusal(format!(
                                    "role {id:?} field fallback entry {at} is {}; each entry must be a non-empty route name",
                                    display(other)
                                )));
                            }
                        }
                    }
                }
                other => {
                    return Err(role_refusal(format!(
                        "role {id:?} field fallback is {}; it is an ordered list of at most {} route names, for example [\"deepseek-v4-flash\"]",
                        display(other),
                        crate::fallback::MAX_FALLBACK
                    )));
                }
            }
        }

        if let Some(v) = field(entry, "thinking") {
            match v {
                Value::String(t) if sandbar_agent::model::is_thinking_level(t) => {}
                Value::String(t) => {
                    return Err(role_refusal(format!(
                        "role {id:?} field thinking is {t:?}; it must be one of off, minimal, low, medium, high, xhigh, max"
                    )));
                }
                other => {
                    return Err(role_refusal(format!(
                        "role {id:?} field thinking is {}; it must be one of off, minimal, low, medium, high, xhigh, max",
                        display(other)
                    )));
                }
            }
        }

        match field(entry, "prompt") {
            Some(Value::String(p)) if !p.trim().is_empty() => {
                let path = Path::new(p);
                if path.is_absolute()
                    || path.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::Prefix(_) | std::path::Component::RootDir))
                {
                    return Err(role_refusal(format!(
                        "role {id:?} field prompt is {p:?}; it must be a relative path under the project file's directory"
                    )));
                }
                if let Some(base) = base {
                    let full = base.join(path);
                    match std::fs::metadata(&full) {
                        Ok(m) if m.is_file() => {}
                        Ok(_) => {
                            return Err(role_refusal(format!(
                                "role {id:?} field prompt is {p:?}; {} is not a file",
                                full.display()
                            )));
                        }
                        Err(e) => {
                            return Err(role_refusal(format!(
                                "role {id:?} field prompt is {p:?}; {} does not exist or cannot be read: {e}",
                                full.display()
                            )));
                        }
                    }
                }
            }
            Some(v) => {
                return Err(role_refusal(format!(
                    "role {id:?} field prompt is {}; it must be a non-empty relative path",
                    display(v)
                )));
            }
            None => {
                if default_prompt(id).is_none() {
                    return Err(role_refusal(format!(
                        "role {id:?} field prompt is missing and sandbar has no default prompt for that id; name a prompt file"
                    )));
                }
            }
        }
    }
    Ok(())
}

/// The declared roles, in id order.
pub fn role_ids(project: &ProjectFile) -> Vec<String> {
    project.roles.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

/// A named refusal for a role the project does not declare, listing what it does declare.
pub fn unknown_role(project: &ProjectFile, role_id: &str) -> String {
    let known = role_ids(project);
    format!(
        "role {role_id:?} is not declared in the project file; the roles are {}",
        if known.is_empty() { "none".to_owned() } else { known.join(", ") }
    )
}

fn declared_string(o: &serde_json::Map<String, Value>, role_id: &str, name: &str) -> Result<Option<String>, String> {
    match o.get(name) {
        Some(Value::String(s)) => {
            let s = s.trim();
            if s.is_empty() {
                Err(format!("role {role_id:?} field {name} is missing or empty"))
            } else {
                Ok(Some(s.to_owned()))
            }
        }
        Some(_) => Err(format!("role {role_id:?} field {name} is missing or empty")),
        None => Ok(None),
    }
}

/// Resolve a role as the API uses it: the declared entry's model, permission and agent, and
/// its prompt text (read now from the file the entry names, or the built-in default).
pub fn resolve_role(loaded: &LoadedProject, role_id: &str) -> Result<RoleSpec, String> {
    let declared = loaded.project.roles.as_object().and_then(|roles| roles.get(role_id));
    let builtin = builtin_role(role_id);
    let Some(r) = declared else {
        return builtin.ok_or_else(|| unknown_role(&loaded.project, role_id));
    };
    let o = r.as_object().ok_or_else(|| format!("role {role_id:?} field entry is not a table"))?;
    let model = match declared_string(o, role_id, "model")? {
        Some(m) => Some(m),
        None if builtin.is_some() => None,
        None => return Err(format!("role {role_id:?} field model is missing or empty")),
    };
    let permission = match declared_string(o, role_id, "permission")? {
        Some(p) => Some(p),
        None => builtin.as_ref().and_then(|b| b.permission.clone()),
    }
    .ok_or_else(|| format!("role {role_id:?} field permission is missing or empty"))?;
    let agent = match declared_string(o, role_id, "agent")? {
        Some(a) => Some(a),
        None => builtin.as_ref().and_then(|b| b.agent.clone()),
    }
    .ok_or_else(|| format!("role {role_id:?} field agent is missing or empty"))?;
    let thinking = o.get("thinking").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(|t| t.to_ascii_lowercase());
    let fallback: Vec<String> = o
        .get("fallback")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::trim).filter(|e| !e.is_empty()).take(crate::fallback::MAX_FALLBACK).map(str::to_owned).collect())
        .unwrap_or_default();
    let prompt = match o.get("prompt").and_then(Value::as_str) {
        Some(p) => {
            let base = loaded.dir_of(&format!("roles.{role_id}.prompt"));
            let path = base.join(p);
            Some(std::fs::read_to_string(&path).map_err(|e| {
                format!("role {role_id:?} field prompt is {p:?}; {} cannot be read: {e}", path.display())
            })?)
        }
        None => default_prompt(role_id).map(str::to_owned),
    };
    Ok(RoleSpec { id: role_id.to_owned(), prompt, model, fallback, thinking, permission: Some(permission), agent: Some(agent) })
}

/// The model a task runs with: a task's `model_overrides` entry for this role wins over the
/// role's model. Supported shapes are a role-id map (`{"developer": "..."}`), an explicit
/// `{"model": "..."}`, or a bare model string; anything else is ignored.
pub fn model_override(overrides: &Value, role_id: &str) -> Option<String> {
    fn from_value(v: &Value) -> Option<String> {
        match v {
            Value::String(s) => {
                let s = s.trim();
                (!s.is_empty()).then(|| s.to_owned())
            }
            Value::Object(o) => o.get("model").and_then(from_value),
            _ => None,
        }
    }
    match overrides {
        Value::Object(o) => o.get(role_id).and_then(from_value).or_else(|| o.get("model").and_then(from_value)),
        _ => from_value(overrides),
    }
}

fn role_source_file(loaded: &LoadedProject, role_id: &str) -> Option<String> {
    let prefix = format!("roles.{role_id}.");
    for name in ["prompt", "agent", "permission", "model", "fallback", "thinking"] {
        if let Some(path) = loaded.origin_files.get(&format!("{prefix}{name}")) {
            return Some(path.to_string_lossy().into_owned());
        }
    }
    loaded.origin_files.iter().find(|(key, _)| key.starts_with(&prefix)).map(|(_, path)| path.to_string_lossy().into_owned())
}

/// The role summaries the API returns: id -> agent, model and permission, never prompt text.
pub fn summaries(loaded: &LoadedProject) -> Value {
    let mut out = serde_json::Map::new();
    let declared = loaded.project.roles.as_object();
    let mut ids: Vec<String> = BUILTIN_ROLE_IDS.iter().map(|id| (*id).to_owned()).collect();
    if let Some(roles) = declared {
        for id in roles.keys() {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
    }
    ids.sort();
    for id in ids {
        let mut m = BTreeMap::new();
        if let Some(b) = builtin_role(&id) {
            if let Some(agent) = b.agent {
                m.insert("agent".to_owned(), json!(agent));
            }
            if let Some(permission) = b.permission {
                m.insert("permission".to_owned(), json!(permission));
            }
        }
        if let Some(o) = declared.and_then(|roles| roles.get(&id)).and_then(Value::as_object) {
            for name in ["agent", "model", "thinking", "permission"] {
                if let Some(v) = o.get(name).and_then(Value::as_str) {
                    m.insert(name.to_owned(), json!(v));
                }
            }
            if let Some(fallback) = o.get("fallback").and_then(Value::as_array) {
                m.insert("fallback".to_owned(), json!(fallback));
            }
        }
        m.insert("builtin".to_owned(), json!(is_builtin_role(&id)));
        if let Some(file) = role_source_file(loaded, &id) {
            m.insert("declared_in".to_owned(), json!(file));
        }
        out.insert(id, json!(m));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_text(role: &str) -> String {
        format!(
            r#"
version = 1
name = "demo"
[[repositories]]
id = "app"
branch = "main"
mode = "fast-forward"
[workflows.quickdev]
definition = "builtin.quickdev"
[[verifications]]
id = "tests"
repo = "app"
run = "./gate.sh"
{role}
"#
        )
    }

    fn loaded(dir: &Path) -> LoadedProject {
        let text = std::fs::read_to_string(dir.join("app/sandbar.project")).unwrap();
        let project = crate::project::parse_project(&text).unwrap();
        LoadedProject {
            name: project.name.clone(),
            workspace: dir.to_string_lossy().into_owned(),
            file: dir.join("app/sandbar.project").to_string_lossy().into_owned(),
            repo: "app".into(),
            commit: String::new(),
            branch: "main".into(),
            file_text: text, declaration: String::new(),
            overrides: Vec::new(),
            project,
            origins: BTreeMap::new(),
            origin_files: BTreeMap::new(),
        }
    }

    fn workspace(tag: &str, role: &str) -> (std::path::PathBuf, LoadedProject) {
        let d = crate::test_dir(tag);
        std::fs::create_dir_all(d.join("app")).unwrap();
        std::fs::write(d.join("app/sandbar.project"), project_text(role)).unwrap();
        let l = loaded(&d);
        (d, l)
    }

    const DEVELOPER: &str = r#"[roles.developer]
agent = "pi"
model = "deepseek-v4-flash"
permission = "workspace-write"
"#;

    #[test]
    fn a_role_without_a_prompt_gets_the_default_for_its_own_id() {
        let (_d, l) = workspace("roles-default", DEVELOPER);
        let r = resolve_role(&l, "developer").unwrap();
        assert_eq!(r.prompt.as_deref(), Some(DEFAULT_DEVELOPER_PROMPT));
        assert_eq!(r.model.as_deref(), Some("deepseek-v4-flash"));
        assert_eq!(r.permission.as_deref(), Some("workspace-write"));
        assert_eq!(r.agent.as_deref(), Some("pi"));

        let reviewer = r#"[roles.reviewer]
agent = "pi"
model = "deepseek-v4-pro"
permission = "read-only"
"#;
        let (_d, l) = workspace("roles-default-reviewer", reviewer);
        assert_eq!(resolve_role(&l, "reviewer").unwrap().prompt.as_deref(), Some(DEFAULT_REVIEWER_PROMPT));
    }

    #[test]
    fn a_role_may_pin_a_thinking_level_and_a_bad_one_is_refused_by_name() {
        let (_d, l) = workspace("roles-thinking", "[roles.developer]\nagent = \"pi\"\nmodel = \"glm-5.4\"\nthinking = \"high\"\npermission = \"workspace-write\"\n");
        assert_eq!(resolve_role(&l, "developer").unwrap().thinking.as_deref(), Some("high"));

        let d = crate::test_dir("roles-thinking-bad");
        std::fs::create_dir_all(d.join("app")).unwrap();
        let text = project_text("[roles.developer]\nagent = \"pi\"\nmodel = \"glm-5.4\"\nthinking = \"enormous\"\npermission = \"workspace-write\"\n");
        let e = crate::project::parse_project(&text).unwrap_err();
        assert_eq!(e.check, "project-file-roles");
        assert!(e.reason.contains("thinking") && e.reason.contains("enormous"), "{}", e.reason);
    }

    #[test]
    fn a_role_may_name_a_fallback_chain_and_a_bad_one_is_refused_by_name() {
        let (_d, l) = workspace(
            "roles-fallback",
            "[roles.developer]\nagent = \"pi\"\nmodel = \"glm-5.4\"\nfallback = [\"deepseek-v4-flash\", \"deepseek-v4-pro\"]\npermission = \"workspace-write\"\n",
        );
        let r = resolve_role(&l, "developer").unwrap();
        assert_eq!(r.fallback, vec!["deepseek-v4-flash", "deepseek-v4-pro"], "the chain after the model, in declared order");
        assert_eq!(summaries(&l)["developer"]["fallback"], json!(["deepseek-v4-flash", "deepseek-v4-pro"]));

        for (declared, why) in [
            ("fallback = [\"a\", \"b\", \"c\", \"d\"]", "at most 3"),
            ("fallback = [\"a\", \"\"]", "non-empty"),
            ("fallback = [\"a\", 7]", "non-empty"),
            ("fallback = \"deepseek-v4-flash\"", "list"),
        ] {
            let role = format!("[roles.developer]\nagent = \"pi\"\nmodel = \"glm-5.4\"\n{declared}\npermission = \"workspace-write\"\n");
            let e = crate::project::parse_project(&project_text(&role)).unwrap_err();
            assert_eq!(e.check, "project-file-roles", "{declared}: {}", e.reason);
            assert!(e.reason.contains("developer") && e.reason.contains("fallback") && e.reason.contains(why), "{declared}: {}", e.reason);
        }
        let (_d, l) = workspace("roles-fallback-empty", "[roles.developer]\nagent = \"pi\"\nmodel = \"glm-5.4\"\nfallback = []\npermission = \"workspace-write\"\n");
        assert!(resolve_role(&l, "developer").unwrap().fallback.is_empty(), "an empty list declares nothing, as today");
    }

    #[test]
    fn another_id_without_a_prompt_is_refused_at_load_naming_the_role_and_field() {
        let d = crate::test_dir("roles-other-default");
        std::fs::create_dir_all(d.join("app")).unwrap();
        let text = project_text("[roles.custom]\nagent = \"pi\"\nmodel = \"m\"\npermission = \"read-only\"\n");
        let e = crate::project::parse_project(&text).unwrap_err();
        assert_eq!(e.check, "project-file-roles");
        assert!(e.reason.contains("custom") && e.reason.contains("prompt"), "{}", e.reason);
    }

    #[test]
    fn a_named_prompt_is_read_from_the_project_directory_and_must_be_a_file() {
        let (d, l) = workspace(
            "roles-prompt",
            "[roles.custom]\nprompt = \"roles/custom.md\"\nagent = \"pi\"\nmodel = \"m\"\npermission = \"read-only\"\n",
        );
        std::fs::create_dir_all(d.join("app/roles")).unwrap();
        assert!(validate_roles(&l.project.roles, Some(&d.join("app"))).is_err(), "a missing file is refused");
        std::fs::write(d.join("app/roles/custom.md"), "custom role text\n").unwrap();
        validate_roles(&l.project.roles, Some(&d.join("app"))).unwrap();
        assert_eq!(resolve_role(&l, "custom").unwrap().prompt.as_deref(), Some("custom role text\n"));

        std::fs::remove_file(d.join("app/roles/custom.md")).unwrap();
        std::fs::create_dir(d.join("app/roles/custom.md")).unwrap();
        let e = validate_roles(&l.project.roles, Some(&d.join("app"))).unwrap_err();
        assert!(e.reason.contains("custom") && e.reason.contains("not a file"), "{}", e.reason);
    }

    #[test]
    fn loading_a_workspace_refuses_a_missing_prompt_file_before_anything_else() {
        let d = crate::test_dir("roles-load-missing-prompt");
        std::fs::create_dir_all(d.join("app")).unwrap();
        let text = project_text("[roles.developer]\nprompt = \"roles/missing.md\"\nagent = \"pi\"\nmodel = \"m\"\npermission = \"read-only\"\n");
        std::fs::write(d.join("app/sandbar.project"), text).unwrap();
        std::os::unix::fs::symlink("app/sandbar.project", d.join("sandbar.project")).unwrap();
        let e = crate::project::load_workspace(&d).unwrap_err();
        assert_eq!(e.check, "project-file-roles");
        assert!(e.reason.contains("developer") && e.reason.contains("prompt") && e.reason.contains("missing.md"), "{}", e.reason);
    }

    #[test]
    fn agent_permission_and_model_are_refused_by_role_and_field() {
        for (name, role) in [
            ("agent", "[roles.developer]\nagent = \"other\"\nmodel = \"m\"\npermission = \"read-only\"\n"),
            ("permission", "[roles.developer]\nagent = \"pi\"\nmodel = \"m\"\npermission = \"root\"\n"),
            ("model", "[roles.developer]\nagent = \"pi\"\nmodel = \"\"\npermission = \"read-only\"\n"),
        ] {
            let text = project_text(role);
            let e = crate::project::parse_project(&text).unwrap_err();
            assert_eq!(e.check, "project-file-roles");
            assert!(e.reason.contains("developer") && e.reason.contains(name), "{}", e.reason);
        }
    }

    #[test]
    fn a_prompt_path_cannot_be_absolute_or_escape_the_project_directory() {
        for prompt in ["/etc/passwd", "../secret.md", "roles/../../secret.md"] {
            let role = format!("[roles.developer]\nprompt = {prompt:?}\nagent = \"pi\"\nmodel = \"m\"\npermission = \"read-only\"\n");
            let e = crate::project::parse_project(&project_text(&role)).unwrap_err();
            assert_eq!(e.check, "project-file-roles");
            assert!(e.reason.contains("developer") && e.reason.contains("prompt"), "{}", e.reason);
        }
    }

    #[test]
    fn a_task_resolves_the_developers_prompt_model_and_permission_and_the_override_wins() {
        let (d, l) = workspace(
            "roles-task",
            "[roles.developer]\nprompt = \"roles/developer.md\"\nagent = \"pi\"\nmodel = \"role-model\"\npermission = \"read-only\"\n",
        );
        std::fs::create_dir_all(d.join("app/roles")).unwrap();
        std::fs::write(d.join("app/roles/developer.md"), "the task role prompt\n").unwrap();
        let role = resolve_role(&l, TASK_ROLE).unwrap();
        assert_eq!(role.prompt.as_deref(), Some("the task role prompt\n"));
        assert_eq!(role.model.as_deref(), Some("role-model"));
        assert_eq!(role.permission.as_deref(), Some("read-only"));
        assert_eq!(model_override(&json!({"developer": "override-model"}), TASK_ROLE).as_deref(), Some("override-model"));
    }

    #[test]
    fn a_builtin_role_is_offered_without_a_project_entry_and_a_partial_entry_keeps_the_default_prompt() {
        let (_d, l) = workspace("roles-builtin-bot", "");
        let role = resolve_role(&l, "bot").unwrap();
        assert_eq!(role.prompt.as_deref(), Some(DEFAULT_BOT_PROMPT));
        assert_eq!((role.model.as_deref(), role.permission.as_deref(), role.agent.as_deref()), (None, Some("workspace-write"), Some("pi")));

        let (_d, l) = workspace("roles-builtin-bot-model", "[roles.bot]\nmodel = \"deepseek-v4-flash\"\n");
        let role = resolve_role(&l, "bot").unwrap();
        assert_eq!(role.model.as_deref(), Some("deepseek-v4-flash"));
        assert_eq!(role.prompt.as_deref(), Some(DEFAULT_BOT_PROMPT));
        assert_eq!(role.permission.as_deref(), Some("workspace-write"));
        assert_eq!(role.agent.as_deref(), Some("pi"));
    }

    #[test]
    fn a_builtin_role_may_name_its_own_prompt_file_and_a_missing_one_is_refused_by_name() {
        let (d, l) = workspace("roles-builtin-prompt", "[roles.bot]\nprompt = \"roles/bot.md\"\n");
        std::fs::create_dir_all(d.join("app/roles")).unwrap();
        let e = validate_roles(&l.project.roles, Some(&d.join("app"))).unwrap_err();
        assert!(e.reason.contains("bot") && e.reason.contains("prompt") && e.reason.contains("roles/bot.md"), "{}", e.reason);
        std::fs::write(d.join("app/roles/bot.md"), "the project's own bot text\n").unwrap();
        validate_roles(&l.project.roles, Some(&d.join("app"))).unwrap();
        assert_eq!(resolve_role(&l, "bot").unwrap().prompt.as_deref(), Some("the project's own bot text\n"));
    }

    #[test]
    fn an_unknown_task_role_is_refused_by_name_with_the_declared_roles() {
        let (_d, l) = workspace("roles-unknown-task", "");
        let e = resolve_role(&l, "nobody").unwrap_err();
        assert!(e.contains("nobody") && e.contains("none"), "{e}");
        let (_d, l) = workspace("roles-unknown-task-list", DEVELOPER);
        let e = resolve_role(&l, "nobody").unwrap_err();
        assert!(e.contains("nobody") && e.contains("developer"), "{e}");
    }

    #[test]
    fn a_model_override_for_the_role_wins_over_the_roles_model() {
        assert_eq!(model_override(&json!({"developer": "strong"}), "developer").as_deref(), Some("strong"));
        assert_eq!(model_override(&json!({"reviewer": "strong"}), "developer"), None);
        assert_eq!(model_override(&json!({"model": "strong"}), "developer").as_deref(), Some("strong"));
        assert_eq!(model_override(&json!("strong"), "developer").as_deref(), Some("strong"));
        assert_eq!(model_override(&Value::Null, "developer"), None);
    }

    #[test]
    fn the_summaries_never_include_the_prompt_text() {
        let (_d, l) = workspace("roles-summary", DEVELOPER);
        let s = summaries(&l);
        assert_eq!(s["developer"]["agent"], "pi");
        assert_eq!(s["developer"]["model"], "deepseek-v4-flash");
        assert_eq!(s["developer"]["permission"], "workspace-write");
        assert_eq!(s["developer"]["builtin"], true);
        assert_eq!(s["bot"]["builtin"], true);
        assert_eq!(s["bot"]["agent"], "pi");
        assert_eq!(s["bot"]["permission"], "workspace-write");
        assert!(s["bot"].get("model").is_none());
        assert!(s["developer"].get("prompt").is_none());
        assert!(!s.to_string().contains("# Developer"));
    }

    #[test]
    fn the_bot_default_prompt_is_the_bot_discipline_and_names_no_project() {
        assert_eq!(default_prompt("bot"), Some(DEFAULT_BOT_PROMPT));
        for words in ["Act only on tasks you own", "bot/<your name>", "Never merge main", "Sign as yourself", "A wake"] {
            assert!(DEFAULT_BOT_PROMPT.contains(words), "{words}");
        }
        assert!(!DEFAULT_BOT_PROMPT.contains("Orca"));
        assert!(!DEFAULT_BOT_PROMPT.contains(".sandbar"));
    }

    #[test]
    fn the_bot_prompt_opens_the_merge_ticket_when_the_branch_is_worth_merging_tasks_running_or_not() {
        for words in [
            "whenever the branch is worth merging as it stands, tasks of yours running or not",
            "candidate and verifies it",
            "lands after the ticket is decided",
            "A refusal names its reason (nothing ahead, one already open): read",
            "when the branch is worth merging as it stands; a person approves it.",
        ] {
            assert!(DEFAULT_BOT_PROMPT.contains(words), "a bot that keeps tasks running still opens its ticket: {words}");
        }
        assert!(
            !DEFAULT_BOT_PROMPT.contains("nothing of yours is running") && !DEFAULT_BOT_PROMPT.contains("a task of yours still running"),
            "the rule that told a busy bot to wait for a quiet branch is gone from the prompt"
        );
    }

    #[test]
    fn the_bot_prompt_makes_a_finding_a_task_names_the_closed_person_list_and_reports_a_wait_once() {
        let p = DEFAULT_BOT_PROMPT;
        for words in [
            "A finding is a task",
            "A problem you find outside the task in hand",
            "becomes a task of its own",
            "Open it with `open_task`",
            "what you found, where (file and line)",
            "came from work on another ticket",
            "whether to open a task is not a step",
            "\"should this be a ticket?\" is answered by opening one",
            "Widening the task in hand and opening a new one are different acts",
        ] {
            assert!(p.contains(words), "a finding becomes its own task: {words}");
        }
        for words in [
            "A person decides a short, closed list, and nothing else",
            "approving a merge ticket, or a landing on the project's branch for a task that is not",
            "cancelling or closing a task that is not yours",
            "relaxing any check or permission",
            "hardware, money, or a decision outside the repositories",
            "still ask for the flag you may not flip",
            "do not ask for work you can do",
        ] {
            assert!(p.contains(words), "the closed person list: {words}");
        }
        for words in [
            "A person-decision that is still open is reported once",
            "N items still wait on you",
            "never the same list",
            "A ten-minute tick is not a reason to repeat a list",
            "A wake that finds only the waits you already reported",
        ] {
            assert!(p.contains(words), "a wait is reported once: {words}");
        }
        for words in [
            "Do not widen the scope of the task in hand",
            "never another bot's branch or checkout, never a person's",
            "Still forbidden, in a round or out of it",
            "and never `approve`",
        ] {
            assert!(p.contains(words), "the hard lines still hold: {words}");
        }
    }

    #[test]
    fn the_bot_prompt_and_the_session_preamble_say_a_bot_closes_its_own_task_through_bot_action_cancel() {
        for words in [
            "one you no longer want is yours to",
            "close, not to hand back: `bot_action cancel` on it",
            "A task of yours you no longer want run",
            "It closes `canceled`, the work kept on its branch and",
            "the history written, with you as the actor on the record",
            "another's task and a merge ticket are not yours to close",
        ] {
            assert!(DEFAULT_BOT_PROMPT.contains(words), "a bot closes the task it no longer wants itself: {words}");
        }
        let p = crate::sessions::session_preamble("/work/repo");
        assert!(p.contains("a bot's session is the one exception, signing and cancelling a task it owns through `bot_action`"), "the preamble every session reads agrees with the role prompt: {p}");
        assert!(!p.contains("cannot approve, reject or cancel tasks"), "the preamble no longer tells a bot it cannot cancel its own task: {p}");
    }

    #[test]
    fn the_bot_role_says_staging_is_its_own_step() {
        let p = DEFAULT_BOT_PROMPT;
        let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let hard_line = flat(
            &p.lines()
                .skip_while(|l| !l.starts_with("- You never rebase or continue anything but your own task's round"))
                .take_while(|l| l.starts_with("- ") || l.starts_with("  "))
                .collect::<Vec<_>>()
                .join(" "),
        );
        assert!(hard_line.starts_with("- You never rebase or continue anything but your own task's round and your own merge ticket, and you do neither by hand"), "the hard line stays: {hard_line}");
        let staging = "Staging is not rebasing, and it is yours: a rebase of your own task or your own merge ticket that stopped on a conflict is finished by you resolving the files in its worktree and staging them yourself with `git add <those files>`, then asking `bot_action resolve_rebase`. Refusing that step, or handing the ticket back for it, is wrong: your work is yours to finish.";
        assert!(hard_line.ends_with(&format!("Both are asked of the control plane through `bot_action`. {staging}")), "the hard line on rebasing ends by making staging the bot's own step: {hard_line}");
        let said = flat(p);
        for place in [
            "A refusal names what is still unmerged: resolve it and stage it yourself with `git add`, then ask again.",
            "resolve the files in its worktree, stage them yourself with `git add`, and `bot_action resolve_rebase` on the ticket finishes the rebase;",
        ] {
            assert!(said.contains(place), "the wake lines say the bot stages what it resolved itself: {place}");
        }
        for unnamed in ["resolve and stage it", "its worktree, stage them,", "stage the resolution"] {
            assert!(!said.contains(unnamed), "no line leaves staging without saying whose step it is ({unnamed})");
        }
        let to_a_person: Vec<&str> = said.split(". ").filter(|s| (s.contains("hand_over") || s.contains("hand back") || s.contains("handing")) && s.contains("stag") && !s.contains("is wrong")).collect();
        assert!(to_a_person.is_empty(), "no sentence sends a bot to a person to stage what it resolved: {to_a_person:?}");
    }

    fn project_prompt(repo: &Path, file: &str) -> Option<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if file == "bot.md" {
            if let Some(peer) = std::env::var_os("SANDBAR_BOT_PROMPT_PEER") {
                candidates.push(PathBuf::from(peer));
            }
        }
        if let Some(workspace) = repo.parent() {
            candidates.push(workspace.join("knowledge").join("roles").join(file));
            if let Some(task) = workspace.file_name() {
                candidates.push(workspace.join(format!("{}-knowledge", task.to_string_lossy())).join("roles").join(file));
            }
        }
        candidates.push(PathBuf::from("/work/knowledge/roles").join(file));
        candidates.into_iter().find(|p| p.is_file())
    }

    fn project_bot_prompt(repo: &Path) -> Option<PathBuf> {
        project_prompt(repo, "bot.md")
    }

    fn flat(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn rule_lines(text: &str) -> Vec<String> {
        let (mut rules, mut open) = (Vec::new(), false);
        for line in text.lines() {
            if let Some(rule) = line.strip_prefix("- ") {
                rules.push(rule.to_owned());
                open = true;
            } else if open && line.starts_with("  ") {
                let last = rules.last_mut().unwrap();
                last.push(' ');
                last.push_str(line.trim());
            } else {
                open = false;
            }
        }
        rules.iter().map(|rule| flat(rule)).collect()
    }

    #[test]
    fn the_builtin_bot_prompt_and_the_projects_roles_bot_md_are_byte_identical() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let Some(peer) = project_bot_prompt(repo) else {
            eprintln!(
                "bot prompt pair: not compared: no knowledge checkout beside {} (looked for ../knowledge/roles/bot.md, ../<task>-knowledge/roles/bot.md and /work/knowledge/roles/bot.md; set SANDBAR_BOT_PROMPT_PEER to name the file)",
                repo.display()
            );
            return;
        };
        let text = std::fs::read_to_string(&peer).unwrap_or_else(|e| panic!("cannot read {}: {e}", peer.display()));
        assert_eq!(
            DEFAULT_BOT_PROMPT,
            text,
            "the built-in bot prompt and {} must carry the same text: a project may replace its own prompt, the shipped pair may not drift",
            peer.display()
        );
    }

    #[test]
    fn every_rule_line_of_the_shipped_assistant_and_developer_prompts_is_in_the_projects_copy() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        for (id, shipped) in [("assistant", DEFAULT_ASSISTANT_PROMPT), ("developer", DEFAULT_DEVELOPER_PROMPT)] {
            let file = format!("{id}.md");
            let Some(peer) = project_prompt(repo, &file) else {
                eprintln!(
                    "{id} prompt pair: not compared: no knowledge checkout beside {} (looked for ../knowledge/roles/{file}, ../<task>-knowledge/roles/{file} and /work/knowledge/roles/{file})",
                    repo.display()
                );
                continue;
            };
            let text = std::fs::read_to_string(&peer).unwrap_or_else(|e| panic!("cannot read {}: {e}", peer.display()));
            let said = flat(&text);
            let missing: Vec<String> = rule_lines(shipped).into_iter().filter(|rule| !said.contains(rule.as_str())).collect();
            assert!(
                missing.is_empty(),
                "a shipped rule line is missing from {} (the project's prompt may add rules and rewrap them; a shipped rule may not go missing): {missing:#?}",
                peer.display()
            );
        }
    }

    #[test]
    fn the_default_prompts_are_short_and_say_what_to_report() {
        for (id, text) in [
            ("developer", DEFAULT_DEVELOPER_PROMPT),
            ("reviewer", DEFAULT_REVIEWER_PROMPT),
            ("assistant", DEFAULT_ASSISTANT_PROMPT),
        ] {
            assert!(text.lines().count() <= 40, "{id} is too long");
        }
        assert!(DEFAULT_DEVELOPER_PROMPT.contains("verifications"));
        assert!(DEFAULT_DEVELOPER_PROMPT.contains("what you did NOT verify"));
        assert!(DEFAULT_DEVELOPER_PROMPT.contains("Never claim a check that was not run"));
        assert!(DEFAULT_DEVELOPER_PROMPT.contains("not verified: needs the host"));
        assert!(DEFAULT_DEVELOPER_PROMPT.contains("Never start a long-lived process"));
        assert!(DEFAULT_REVIEWER_PROMPT.contains("no findings"));
        assert!(DEFAULT_REVIEWER_PROMPT.contains("Read the spec first, then the changed files"));
        assert!(DEFAULT_REVIEWER_PROMPT.contains("time budget is in the review input"));
        assert!(DEFAULT_REVIEWER_PROMPT.contains("Notes never block"));
        assert!(DEFAULT_REVIEWER_PROMPT.contains("does not meet the spec"));
        assert!(DEFAULT_REVIEWER_PROMPT.contains("delta diff"));
        assert!(DEFAULT_REVIEWER_PROMPT.contains("prior blocking finding"));
        assert!(!DEFAULT_REVIEWER_PROMPT.contains("never a diff"), "reviewer prompt distinguishes first review from re-review delta input");
        assert!(DEFAULT_ASSISTANT_PROMPT.contains("unless the person asks"));
    }

    #[test]
    fn the_default_assistant_and_bot_prompts_say_to_hand_files_over_on_their_own_initiative() {
        for (id, text) in [("assistant", DEFAULT_ASSISTANT_PROMPT), ("bot", DEFAULT_BOT_PROMPT)] {
            assert!(text.contains("## Handing over files"), "{id} prompt has no such section");
            assert!(
                text.contains("use it on your own initiative to hand over the key files the person"),
                "{id} prompt does not say to hand files over without being asked"
            );
            assert!(text.contains("A picture shows as a thumbnail and other files as cards"), "{id} prompt does not say how files show");
        }
    }

    #[test]
    fn the_default_bot_prompt_teaches_a_small_hand_edit_as_a_land_only_task_on_its_own_branch() {
        let p = DEFAULT_BOT_PROMPT;
        assert!(p.contains("## A small hand edit"), "the bot prompt has no such section");
        for words in [
            "a change a\nverification would not cover",
            "`open_task` with workflow `land-only`, a title and a\ndescription of what changed and why",
            "the declared repositories' main checkouts onto `bot/<your name>`",
            "changes that do not apply\ncleanly are skipped with the reason and nothing is committed",
            "leaves the main checkout clean\non its branch",
            "closes the task with a record that no checks were run",
            "open the merge\nticket for your branch as usual; only a person approves it",
            "Anything with logic in it still goes through a quickdev task",
        ] {
            assert!(p.contains(words), "the hand edit is taught completely: {words:?}");
        }
        for words in [
            "Never commit on the project's branch",
            "The `.git` of a declared repository's main checkout is\n  read-only to your shell",
            "no task of\n  yours lands on the project's branch",
        ] {
            assert!(p.contains(words), "the hard line against committing on main: {words:?}");
        }
        let Some(peer) = project_bot_prompt(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()) else {
            eprintln!("bot prompt pair: not compared: no knowledge checkout beside the sandbar one (set SANDBAR_BOT_PROMPT_PEER to name the file)");
            return;
        };
        assert_eq!(DEFAULT_BOT_PROMPT, std::fs::read_to_string(&peer).unwrap(), "the shipped pair stays byte-identical: {}", peer.display());
    }
}
