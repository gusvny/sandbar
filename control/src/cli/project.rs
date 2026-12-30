//! `sandbar project add | list | show`: thin, readable clients of the API.
#![allow(unreachable_pub)]
use anyhow::bail;

use crate::cli::args::Args;
use crate::cli::client::{Api, arr, cut, opt_obj, s};

pub async fn add(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let Some(ws) = a.pos(0) else { bail!("usage: sandbar project add <workspace>") };
    let ws_path = std::path::Path::new(ws);
    let abs = if ws_path.is_absolute() { ws_path.to_path_buf() } else { std::env::current_dir()?.join(ws_path) };
    let v = api.post("/v1/projects", serde_json::json!({ "workspace": abs })).await?;
    println!("{}  workspace {}  file {}", s(&v, "id"), s(&v, "workspace"), s(&v, "file"));
    println!("  declaration from repository {} at {} (branch {})", s(&v, "repo"), &cut(s(&v, "commit"), 12), s(&v, "branch"));
    print_overrides(&v);
    for r in arr(&v["project"], "repositories") {
        println!("  repository {}  branch {}  mode {}", s(r, "id"), s(r, "branch"), s(r, "mode"));
    }
    for x in arr(&v["project"], "verifications") {
        let how = match (x.get("run").and_then(serde_json::Value::as_str), x.get("tool").and_then(serde_json::Value::as_str)) {
            (Some(r), _) => format!("run {r}"),
            (None, Some(t)) => format!("tool {t}"),
            _ => "-".to_owned(),
        };
        println!("  verification {}  {how}{}", s(x, "id"), disabled_mark(x));
    }
    for w in warnings_of(&v) {
        println!("  warning {w}");
    }
    if let Some(h) = opt_obj(&v, "/project/history_as_knowledge") {
        println!("  history -> knowledge repository {} at {}", h.get("repo").and_then(serde_json::Value::as_str).unwrap_or("(the declaring repository)"), s(h, "path"));
    }
    Ok(())
}

fn print_overrides(v: &serde_json::Value) {
    for line in override_lines(v) {
        println!("{line}");
    }
}

fn override_lines(v: &serde_json::Value) -> Vec<String> {
    arr(v, "overrides")
        .iter()
        .map(|o| {
            let where_ = match (s(o, "repo"), s(o, "commit")) {
                ("", _) => "the workspace root's own file, in no repository".to_owned(),
                (repo, commit) => format!("repository {repo} at {}", &cut(commit, 12)),
            };
            let keys: Vec<&str> = arr(o, "keys").iter().filter_map(|k| k.as_str()).collect();
            let sets = if keys.is_empty() { "sets nothing".to_owned() } else { format!("sets {}", keys.join(", ")) };
            format!("  override {}  ({where_})  {sets}", s(o, "file"))
        })
        .collect()
}

fn disabled_mark(x: &serde_json::Value) -> &'static str {
    if x.get("disabled").and_then(serde_json::Value::as_bool) == Some(true) { "  (disabled)" } else { "" }
}

fn warnings_of(v: &serde_json::Value) -> Vec<String> {
    arr(v, "warnings").iter().filter_map(|w| w.as_str().map(str::to_owned)).collect()
}

fn role_lines(v: &serde_json::Value) -> Vec<String> {
    let mut roles: Vec<(&String, &serde_json::Value)> = v["roles"].as_object().map(|o| o.iter().collect()).unwrap_or_default();
    roles.sort_by(|a, b| a.0.cmp(b.0));
    roles
        .into_iter()
        .map(|(id, r)| {
            let builtin = r.get("builtin").and_then(serde_json::Value::as_bool) == Some(true);
            let declared = r.get("declared_in").and_then(serde_json::Value::as_str).filter(|f| !f.is_empty());
            let origin = match (builtin, declared) {
                (true, Some(file)) => format!("built in, declared by {file}"),
                (true, None) => "built in".to_owned(),
                (false, Some(file)) => format!("declared by {file}"),
                (false, None) => "declared".to_owned(),
            };
            let shown = |name: &str| r.get(name).and_then(serde_json::Value::as_str).filter(|x| !x.trim().is_empty()).unwrap_or("-");
            format!("  role {id}  {origin}  agent {}  model {}  permission {}", shown("agent"), shown("model"), shown("permission"))
        })
        .collect()
}

pub async fn remove(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["force"], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar project remove <id> [--force]") };
    let force = a.has("force");
    let v = match api.request(reqwest::Method::DELETE, &format!("/v1/projects/{id}{}", if force { "?force=true" } else { "" }), None, true).await {
        Ok(v) => v,
        Err(e) => {
            let msg = format!("{e:#}");
            if !force && msg.contains("project-has-open-tasks") {
                bail!("{msg}\n  (sandbar project remove {id} --force cancels them first, then removes the project)");
            }
            bail!("{msg}")
        }
    };
    println!("project {}  removed", s(&v, "id"));
    let canceled: Vec<&str> = v.get("canceled").and_then(serde_json::Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    if !canceled.is_empty() {
        println!("  canceled first ({}): {}", canceled.len(), canceled.join(", "));
    }
    let without: Vec<&str> = v.get("without_history").and_then(serde_json::Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    if !without.is_empty() {
        println!("  closed without history (the project's workspace is gone): {}", without.join(", "));
    }
    Ok(())
}

pub async fn list(a: Args, _api: &Api) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    // Read from the database directly (read-only): the API has no project list endpoint.
    let store = crate::store::Store::open_read_only(&crate::cli::paths::Paths::new()?.home)?;
    let ids: Vec<(String, String)> = store.projects()?.into_iter().map(|p| (p.id, p.workspace)).collect();
    println!("{:<16} {}", "project", "workspace");
    for (id, ws) in ids {
        println!("{id:<16} {ws}");
    }
    Ok(())
}

pub async fn show(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar project show <id>") };
    let v = api.get(&format!("/v1/projects/{id}")).await?;
    println!("project {}  workspace {}", s(&v, "id"), s(&v, "workspace"));
    println!("  file {}  (repository {}, branch {}, commit {})", s(&v, "file"), s(&v, "repo"), s(&v, "branch"), &cut(s(&v, "commit"), 12));
    print_overrides(&v);
    for r in arr(&v["project"], "repositories") {
        println!("  repository {}  branch {}  mode {}", s(r, "id"), s(r, "branch"), s(r, "mode"));
    }
    for (k, w) in v.pointer("/project/workflows").and_then(serde_json::Value::as_object).map(|o| o.iter().collect::<Vec<_>>()).unwrap_or_default() {
        println!("  workflow {k}  {}{}{}", w.get("definition").and_then(serde_json::Value::as_str).unwrap_or("-"), match w.get("approve").and_then(serde_json::Value::as_str) {
            Some(a) => format!("  approve = \"{a}\""),
            None => String::new(),
        }, disabled_mark(w));
    }
    for line in role_lines(&v) {
        println!("{line}");
    }
    for x in arr(&v["project"], "verifications") {
        let how = match (x.get("run").and_then(serde_json::Value::as_str), x.get("tool").and_then(serde_json::Value::as_str)) {
            (Some(r), _) => format!("run {r}"),
            (None, Some(t)) => format!("tool {t}"),
            _ => "-".to_owned(),
        };
        println!("  verification {}  {how}{}", s(x, "id"), disabled_mark(x));
    }
    for w in warnings_of(&v) {
        println!("  warning {w}");
    }
    if let Some(h) = opt_obj(&v, "/project/history_as_knowledge") {
        println!("  history -> knowledge repository {} at {}", h.get("repo").and_then(serde_json::Value::as_str).unwrap_or("(the declaring repository)"), s(h, "path"));
    } else {
        println!("  history -> <workspace>/.sandbar/history");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_lines_say_which_roles_are_built_in_and_where_the_others_were_declared() {
        let v = serde_json::json!({"roles": {
            "bot": {"agent": "pi", "permission": "workspace-write", "builtin": true},
            "developer": {"agent": "pi", "model": "m", "permission": "workspace-write", "builtin": true, "declared_in": "/w/app/sandbar.project"},
            "custom": {"agent": "pi", "model": "x", "permission": "read-only", "builtin": false, "declared_in": "/w/app/roles/custom.project"},
        }});
        assert_eq!(
            role_lines(&v),
            vec![
                "  role bot  built in  agent pi  model -  permission workspace-write",
                "  role custom  declared by /w/app/roles/custom.project  agent pi  model x  permission read-only",
                "  role developer  built in, declared by /w/app/sandbar.project  agent pi  model m  permission workspace-write",
            ]
        );
        assert!(role_lines(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn the_override_lines_name_each_file_where_it_lives_and_what_it_set() {
        let v = serde_json::json!({
            "file": "/w/knowledge/sandbar.project",
            "overrides": [
                {"file": "/w/app/second.project", "repo": "app", "commit": "0123456789abcdef0123", "keys": ["name", "roles.developer.thinking"]},
                {"file": "/w/sandbar.project", "repo": null, "commit": null, "keys": ["roles.developer.model"]},
                {"file": "/w/empty.project", "repo": null, "commit": null, "keys": []},
            ]
        });
        assert_eq!(
            override_lines(&v),
            vec![
                "  override /w/app/second.project  (repository app at 0123456789a…)  sets name, roles.developer.thinking",
                "  override /w/sandbar.project  (the workspace root's own file, in no repository)  sets roles.developer.model",
                "  override /w/empty.project  (the workspace root's own file, in no repository)  sets nothing",
            ]
        );
        assert!(override_lines(&serde_json::json!({"overrides": []})).is_empty());
        assert!(override_lines(&serde_json::json!({})).is_empty(), "an older control plane that sends no `overrides` adds no line");
    }
}
