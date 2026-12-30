//! `sandbar session new | say | model | rename | stop | list | show | end`: a plain chat with
//! a role, in the project's main checkouts (12-sessions).
//!
//!   sandbar session new --project <id> [--role <role>] [--model <id>] [--title <name>]
//!                                                              a session id and its title
//!   sandbar session say <id> "<text>"                          one turn: prints the text as it
//!                                                               arrives, tool lines to stderr
//!   sandbar session model <id> [<new-model>]                   print or change the model
//!   sandbar session rename <id> "<title>"                      rename an open session
//!   sandbar session stop <id>                                  kill the running turn
//!   sandbar session list [--project <id>]                      id, title, project, role, model, ended, preview
//!   sandbar session show <id>                                  the title, model and messages
//!   sandbar session end <id>                                   stop, revoke the token, end
#![allow(unreachable_pub)]
use std::io::Write;

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

use crate::cli::args::Args;
use crate::cli::client::{Api, arr, cut, s};
use crate::cli::client::list as items;

/// The `session new` request body from its flags.
pub fn new_body(a: &Args) -> anyhow::Result<Value> {
    a.check(&["project", "role", "model", "title"], &["project"])?;
    let project = a.value("project").context("--project <id> is required")?;
    let mut body = json!({ "project": project });
    if let Some(role) = a.value("role") {
        let role = role.trim();
        if role.is_empty() {
            bail!("--role must not be empty");
        }
        body["role"] = json!(role);
    }
    if let Some(model) = a.value("model") {
        let model = model.trim();
        if model.is_empty() {
            bail!("--model must not be empty");
        }
        body["model"] = json!(model);
    }
    if let Some(title) = a.value("title") {
        body["title"] = json!(title);
    }
    Ok(body)
}

pub async fn new(a: Args, api: &Api) -> anyhow::Result<()> {
    let body = new_body(&a)?;
    let v = api.post("/v1/sessions", body).await?;
    println!("session {}  title {}  project {}  role {}  model {}", s(&v, "id"), s(&v, "title"), s(&v, "project"), s(&v, "role"), s(&v, "model"));
    Ok(())
}

/// `session model <id> [<new-model>]`: the id and the optional new model, from the
/// positional arguments.
pub fn model_args(a: &Args) -> anyhow::Result<(String, Option<String>)> {
    a.check(&[], &[])?;
    let id = a.pos.first().cloned().context("usage: sandbar session model <id> [<new-model>]")?;
    let new_model = match a.pos.get(1) {
        Some(m) if m.trim().is_empty() => bail!("the new model must not be empty"),
        Some(m) => Some(m.trim().to_owned()),
        None => None,
    };
    if a.pos.len() > 2 {
        bail!("usage: sandbar session model <id> [<new-model>]");
    }
    Ok((id, new_model))
}

pub async fn model(a: Args, api: &Api) -> anyhow::Result<()> {
    let (id, new_model) = model_args(&a)?;
    let v = match new_model {
        None => api.get(&format!("/v1/sessions/{id}")).await?,
        Some(model) => api.request(reqwest::Method::PATCH, &format!("/v1/sessions/{id}"), Some(&json!({ "model": model })), false).await?,
    };
    println!("session {id}  model {}", s(&v, "model"));
    Ok(())
}

/// `session rename <id> "<title>"`: the id and the new title, from the positional arguments.
pub fn rename_args(a: &Args) -> anyhow::Result<(String, String)> {
    a.check(&[], &[])?;
    let (Some(id), Some(title)) = (a.pos.first().cloned(), a.pos.get(1).cloned()) else {
        bail!("usage: sandbar session rename <id> \"<title>\"");
    };
    if a.pos.len() > 2 {
        bail!("usage: sandbar session rename <id> \"<title>\" (quote the title as one argument)");
    }
    Ok((id, title))
}

pub async fn rename(a: Args, api: &Api) -> anyhow::Result<()> {
    let (id, title) = rename_args(&a)?;
    let v = api.request(reqwest::Method::PATCH, &format!("/v1/sessions/{id}"), Some(&json!({ "title": title })), false).await?;
    println!("session {id}  title {}", s(&v, "title"));
    Ok(())
}

/// One turn: the text is printed as it arrives; tool calls go to stderr as `→ bash ls …`
/// and `✓ bash`; the last line is the summary with usage.
pub async fn say(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let (Some(id), Some(text)) = (a.pos.first().cloned(), a.pos.get(1).cloned()) else {
        bail!("usage: sandbar session say <id> \"<text>\"");
    };
    if a.pos.len() > 2 {
        bail!("usage: sandbar session say <id> \"<text>\" (quote the text as one argument)");
    }
    let mut chars = 0usize;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut done: Option<Value> = None;
    let mut tool_stack: Vec<String> = Vec::new();
    api.sse(&format!("/v1/sessions/{id}/messages"), json!({ "text": text }), |event, data| {
        match event {
            "text" => {
                if let Ok(Value::String(t)) = serde_json::from_str::<Value>(data) {
                    chars += t.chars().count();
                    let _ = out.write_all(t.as_bytes());
                    let _ = out.flush();
                }
            }
            "tool" => {
                if let Ok(v) = serde_json::from_str::<Value>(data) {
                    let (phase, name, summary) = (s(&v, "phase"), s(&v, "name"), s(&v, "summary"));
                    if phase == "start" {
                        tool_stack.push(name.to_owned());
                        eprintln!("  → {name} {}", cut(summary, 100));
                    } else {
                        tool_stack.pop();
                        eprintln!("  ✓ {name}{}", if summary == "error" { " (error)".to_owned() } else { String::new() });
                    }
                }
            }
            "done" => {
                if let Ok(v) = serde_json::from_str::<Value>(data) {
                    done = Some(v);
                }
            }
            _ => {}
        }
    })
    .await?;
    let _ = writeln!(out);
    let Some(d) = done else { bail!("the stream ended without a done event") };
    let u = &d["usage"];
    println!("done {}  turns {}  tokens in/out/cached {}/{}/{}", s(&d, "status"), d["turns"], u["input"], u["output"], u["cached"]);
    if !d["error"].is_null() {
        eprintln!("  error: {}", d["error"].as_str().unwrap_or(""));
    }
    Ok(())
}

pub async fn stop(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let id = a.pos.first().context("usage: sandbar session stop <id>")?;
    let v = api.post(&format!("/v1/sessions/{id}/stop"), json!({})).await?;
    println!("session {id}: {}", if v["stopped"].as_bool() == Some(true) { "the running turn was stopped" } else { "no turn was running" });
    Ok(())
}

pub async fn list(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["project"], &[])?;
    let mut q = String::new();
    if let Some(p) = a.value("project") {
        q.push_str(&format!("?project={}", p));
    }
    let v = api.get(&format!("/v1/sessions{q}")).await?;
    println!("{:<12} {:<18} {:<12} {:<10} {:<20} {:<7} {:<5} {}", "id", "title", "project", "role", "model", "ended", "busy", "last message");
    for x in items(&v, "") {
        println!("{:<12} {:<18} {:<12} {:<10} {:<20} {:<7} {:<5} {}", s(x, "id"), cut(s(x, "title"), 18), s(x, "project"), s(x, "role"), s(x, "model"), if x["ended"].as_bool() == Some(true) { "yes" } else { "-" }, if x["busy"].as_bool() == Some(true) { "yes" } else { "-" }, cut(s(x, "preview"), 70));
    }
    println!("{} session(s)", items(&v, "").len());
    Ok(())
}

fn message_head(m: &Value) -> String {
    let role = s(m, "role");
    if role != "user" {
        return format!("{role}{}", match m["status"].as_str() { Some(st) if st != "done" => format!(" [{st}]"), _ => String::new() });
    }
    let source = &m["source"];
    let kind = source["kind"].as_str().unwrap_or("");
    if kind == "time" || kind == "task" {
        let subscription = source["subscription"].as_str().unwrap_or("?");
        let condition = source["condition"].as_str().unwrap_or("?");
        let coalesced = source["coalesced"].as_i64().unwrap_or(1);
        let count = if coalesced > 1 { format!(" · {coalesced} fires") } else { String::new() };
        return format!("reminder · {kind} subscription {subscription} · {condition}{count}");
    }
    "you".to_owned()
}

pub async fn show(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["all"], &[])?;
    let id = a.pos.first().context("usage: sandbar session show <id> [--all]")?;
    let v = api.get(&format!("/v1/sessions/{id}")).await?;
    println!("session {}  title {}  project {}  role {}  model {}  {}", s(&v, "id"), s(&v, "title"), s(&v, "project"), s(&v, "role"), s(&v, "model"), if v["ended"].as_bool() == Some(true) { "ended" } else if v["busy"].as_bool() == Some(true) { "a turn is running" } else { "open" });
    if !s(&v, "agent_session").is_empty() {
        println!("  pi session {}", s(&v, "agent_session"));
    }
    let mut messages: Vec<Value> = arr(&v, "messages").iter().cloned().collect();
    let mut older = v["older_count"].as_u64().unwrap_or(0);
    if a.has("all") {
        while older > 0 {
            let Some(before) = messages.first().and_then(|m| m["id"].as_i64()) else { break };
            let page = api.get(&format!("/v1/sessions/{id}?before={before}")).await?;
            let mut earlier: Vec<Value> = arr(&page, "messages").iter().cloned().collect();
            if earlier.is_empty() {
                break;
            }
            earlier.append(&mut messages);
            messages = earlier;
            older = page["older_count"].as_u64().unwrap_or(0);
        }
    } else if older > 0 {
        println!("  ({older} earlier messages are not loaded; sandbar session show {id} --all reads them)");
    }
    for m in &messages {
        let head = message_head(m);
        println!();
        println!("  [{head}] {}", s(m, "at"));
        for line in s(m, "text").lines() {
            println!("  {line}");
        }
        let u = &m["usage"];
        if u.is_object() {
            println!("  (turns {}, tokens in/out/cached {}/{}/{})", u["turns"], u["input"], u["output"], u["cached"]);
        }
    }
    Ok(())
}

pub async fn end(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let id = a.pos.first().context("usage: sandbar session end <id>")?;
    let v = api.post(&format!("/v1/sessions/{id}/end"), json!({})).await?;
    println!("session {id}: {}", if v["ended_now"].as_bool() == Some(true) { "ended; its token is revoked and its messages are kept" } else { "ended (already was); its messages are kept" });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Args {
        Args::parse(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn session_new_takes_an_optional_model_and_the_cli_model_command_takes_id_and_new_model() {
        let with_model = new_body(&args(&["--project", "demo", "--role", "developer", "--model", "deepseek-v4-pro"])).unwrap();
        assert_eq!(with_model, json!({"project": "demo", "role": "developer", "model": "deepseek-v4-pro"}));
        let without_model = new_body(&args(&["--project", "demo", "--role", "developer"])).unwrap();
        assert_eq!(without_model, json!({"project": "demo", "role": "developer"}));
        let with_default_role = new_body(&args(&["--project", "demo"])).unwrap();
        assert_eq!(with_default_role, json!({"project": "demo"}), "without --role the project's [sessions] role decides");
        let with_title = new_body(&args(&["--project", "demo", "--role", "developer", "--title", "Harbor Seal"])).unwrap();
        assert_eq!(with_title, json!({"project": "demo", "role": "developer", "title": "Harbor Seal"}));

        assert_eq!(rename_args(&args(&["251130-aB3d", "Manta"])).unwrap(), ("251130-aB3d".to_owned(), "Manta".to_owned()));
        assert!(rename_args(&args(&["251130-aB3d"])).is_err());
        assert!(rename_args(&args(&["one", "two", "three"])).is_err());

        assert_eq!(model_args(&args(&["251130-aB3d"])).unwrap(), ("251130-aB3d".to_owned(), None));
        assert_eq!(model_args(&args(&["251130-aB3d", "deepseek-v4-flash"])).unwrap(), ("251130-aB3d".to_owned(), Some("deepseek-v4-flash".to_owned())));
        assert!(model_args(&args(&["one", "two", "three"])).is_err());
        assert!(new_body(&args(&["--project", "demo", "--role", "developer", "--unknown", "x"])).is_err());
    }
    #[test]
    fn show_prints_a_wake_as_a_reminder_and_a_person_as_you() {
        let wake = json!({"role": "user", "source": {"kind": "task", "subscription": "261207-sub1", "condition": "landed", "coalesced": 3}});
        assert_eq!(message_head(&wake), "reminder · task subscription 261207-sub1 · landed · 3 fires");
        let time = json!({"role": "user", "source": {"kind": "time", "subscription": "261207-sub2", "condition": "delay", "coalesced": 1}});
        assert_eq!(message_head(&time), "reminder · time subscription 261207-sub2 · delay");
        assert_eq!(message_head(&json!({"role": "user", "text": "go left"})), "you");
        assert_eq!(message_head(&json!({"role": "user", "source": {"kind": "person"}})), "you");
        assert_eq!(message_head(&json!({"role": "assistant", "status": "stopped"})), "assistant [stopped]");
    }

}
