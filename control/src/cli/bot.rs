//! `sandbar bot new | list | show | goal`: a bot is a session with a name, a project, a role
//! and a model, and an optional one-line goal (261204-xLfa, 261205-1EkY). A person sets or
//! changes the goal at any time and the change lands in the bot's session as a system line; a
//! bot may ask for one but never change it. `new --watch <name>` also creates the design's
//! night-watch subscription, daily at 03:00 local (261204-P9w9); no UI in this slice.
#![allow(unreachable_pub)]
use anyhow::bail;
use serde_json::{Value, json};

use crate::cli::args::Args;
use crate::cli::client::{Api, arr, s};
use crate::cli::client::list as items;

fn urlencode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// A goal as the printer shows it: the line, or `-` when the bot has none.
fn goal_or_dash(v: &Value) -> &str {
    let goal = s(v, "goal");
    if goal.trim().is_empty() {
        "-"
    } else {
        goal
    }
}

/// The flags `bot new` takes, and the ones it insists on: the goal is not among them, because
/// a bot may start without one (261205-1EkY).
const NEW_FLAGS: &[&str] = &["project", "role", "model", "name", "goal", "watch"];
const NEW_REQUIRED: &[&str] = &["project", "name"];

/// The goal line a `bot goal` call sends: the text as given, or empty for `--clear`. A call
/// naming neither a line nor `--clear` names no change, and two goals at once are two changes.
fn goal_text(text: Option<&str>, clear: bool) -> anyhow::Result<String> {
    match (text, clear) {
        (Some(text), false) => Ok(text.trim().to_owned()),
        (None, true) => Ok(String::new()),
        (Some(text), true) if text.trim().is_empty() => Ok(String::new()),
        (Some(_), true) => bail!("--clear and a goal line name two changes; give one"),
        (None, false) => bail!("usage: sandbar bot goal <name> [--project <id>] [--by <actor>] \"<text>\" | --clear"),
    }
}

fn new_body(a: &Args) -> anyhow::Result<Value> {
    let mut body = json!({
        "project": a.value("project").unwrap(),
        "name": a.value("name").unwrap(),
        "goal": a.value("goal").unwrap_or(""),
    });
    if let Some(r) = a.value("role") {
        if r.trim().is_empty() {
            bail!("--role must not be empty");
        }
        body["role"] = json!(r);
    }
    if let Some(m) = a.value("model") {
        if m.trim().is_empty() {
            bail!("--model must not be empty");
        }
        body["model"] = json!(m);
    }
    Ok(body)
}

pub async fn new(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(NEW_FLAGS, NEW_REQUIRED)?;
    if a.has("watch") && a.value("watch").is_none() {
        bail!("--watch needs a name; write --watch <name>");
    }
    let body = new_body(&a)?;
    let v = api.post("/v1/bots", body).await?;
    println!("bot {}  session {}  project {}  role {}  model {}", s(&v, "name"), s(&v, "id"), s(&v, "project"), s(&v, "role"), s(&v, "model"));
    println!("  goal {}", goal_or_dash(&v));
    // `--watch <name>` gives the bot the design's first subscription: every day at 03:00
    // local, the prompt the night watch wakes with (261204-P9w9).
    if let Some(watch) = a.value("watch").map(str::trim).filter(|w| !w.is_empty()) {
        let session = s(&v, "id");
        let body = json!({
            "source": {"kind": "time", "name": watch},
            "condition": {"mode": "daily", "hour": 3, "minute": 0},
            "prompt": "run the whole fault suite; a red check names what to reopen",
            "once": false,
        });
        let sub = api.post(&format!("/v1/sessions/{}/subscriptions", urlencode(session)), body).await?;
        println!("  watch {}  {}  next {}", s(&sub, "condition_summary"), s(&sub, "id"), s(&sub, "next_due_at"));
    }
    Ok(())
}

pub async fn list(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["project"], &[])?;
    let q = a.value("project").map(|p| format!("?project={}", urlencode(p))).unwrap_or_default();
    let v = api.get(&format!("/v1/bots{q}")).await?;
    println!("{:<16} {:<12} {:<10} {:<20} {:<7} {:<6} {}", "name", "project", "role", "model", "open", "tasks", "goal");
    for b in items(&v, "") {
        println!("{:<16} {:<12} {:<10} {:<20} {:<7} {:<6} {}", s(b, "name"), s(b, "project"), s(b, "role"), s(b, "model"), if b["open"].as_bool() == Some(true) { "yes" } else { "-" }, b.get("tasks_owned").and_then(Value::as_i64).unwrap_or(0), goal_or_dash(b));
    }
    println!("{} bot(s)", items(&v, "").len());
    Ok(())
}

pub async fn show(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["project"], &[])?;
    let Some(name) = a.pos(0) else { bail!("usage: sandbar bot show <name> [--project <id>]") };
    let q = a.value("project").map(|p| format!("?project={}", urlencode(p))).unwrap_or_default();
    let v = api.get(&format!("/v1/bots/{}{q}", urlencode(name))).await?;
    println!("bot {}  session {}  project {}  role {}  model {}", s(&v, "name"), s(&v, "id"), s(&v, "project"), s(&v, "role"), s(&v, "model"));
    println!("  goal {}", goal_or_dash(&v));
    println!("  {}  owns {} task(s)", if v["open"].as_bool() == Some(true) { "open" } else { "ended" }, v.get("tasks_owned").and_then(Value::as_i64).unwrap_or(0));
    Ok(())
}

fn goal_report(v: &Value) -> Vec<String> {
    let mut out = vec![format!("bot {}  session {}  goal {}", s(v, "name"), s(v, "session"), goal_or_dash(v))];
    for err in arr(v, "session_notice_errors") {
        out.push(format!("  not said in the bot's session: {}", err.as_str().unwrap_or("-")));
    }
    out
}

/// `sandbar bot goal <name> [--project <id>] [--by <actor>] "<text>"`, or `--clear`: a person
/// sets the bot's one-line goal, or takes it away. `--by` is attribution, not authentication,
/// and names a person; a bot's own name is refused by the control plane, by the rule.
pub async fn goal(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["project", "by", "clear"], &[])?;
    let Some(name) = a.pos(0) else { bail!("usage: sandbar bot goal <name> [--project <id>] [--by <actor>] \"<text>\" | --clear") };
    let text = goal_text(a.pos(1), a.has("clear"))?;
    let mut body = json!({"goal": text});
    if let Some(project) = a.value("project") {
        body["project"] = json!(project);
    }
    if let Some(by) = a.value("by") {
        body["by"] = json!(by);
    }
    let v = api.post(&format!("/v1/bots/{}/goal", urlencode(name)), body).await?;
    for line in goal_report(&v) {
        println!("{line}");
    }
    Ok(())
}

pub async fn set_delivery(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["project"], &[])?;
    let Some(name) = a.pos(0) else { bail!("usage: sandbar bot set-delivery <name> <off|task-pr|merge-pr> [--project <id>]") };
    let Some(mode) = a.pos(1).map(str::trim) else { bail!("usage: sandbar bot set-delivery <name> <off|task-pr|merge-pr> [--project <id>]") };
    if !crate::github::valid_delivery_mode(mode) {
        bail!("invalid delivery mode {mode:?}: expected one of off, task-pr, merge-pr");
    }
    let path = match a.value("project").filter(|p| !p.trim().is_empty()) {
        Some(p) => format!("/v1/bots/{}?project={}", urlencode(name), urlencode(p)),
        None => format!("/v1/bots/{}", urlencode(name)),
    };
    let v = api.patch_as(&path, json!({"delivery_mode": mode}), None).await?;
    println!("bot {}  delivery_mode {}", v.get("name").and_then(Value::as_str).unwrap_or(name), v.get("delivery_mode").and_then(Value::as_str).unwrap_or(mode));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn a_fake_control_plane(requests: usize) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let record = seen.clone();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            for _ in 0..requests {
                let (mut s, _) = loop {
                    match listener.accept() {
                        Ok(pair) => break pair,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(10)),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return,
                        Err(e) => panic!("accept: {e}"),
                    }
                };
                s.set_nonblocking(false).unwrap();
                let mut raw: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n".as_slice()) {
                        let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                        let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                        if raw.len() >= end + 4 + len {
                            break;
                        }
                    }
                    match s.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => raw.extend_from_slice(&buf[..n]),
                        Err(_) => break,
                    }
                }
                let request = String::from_utf8_lossy(&raw).into_owned();
                let body = if request.starts_with("POST /v1/bots ") {
                    r#"{"name":"nightwatch","id":"sess-1","project":"demo","role":"bot","model":"m","goal":"watch the suite"}"#
                } else {
                    r#"{"id":"sub-1","condition_summary":"every day at 03:00","next_due_at":"2026-12-09T03:00:00Z"}"#
                };
                write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
                record.lock().unwrap().push(request);
            }
        });
        (port, seen, server)
    }

    fn body_of(request: &str) -> Value {
        let start = request.find("\r\n\r\n").map(|i| i + 4).unwrap_or(request.len());
        serde_json::from_str(&request[start..]).unwrap_or(Value::Null)
    }

    fn argv(words: &[&str]) -> Args {
        Args::parse(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[tokio::test]
    async fn a_create_with_a_goal_and_a_watch_asks_for_the_watch_after_the_create() {
        let (port, seen, server) = a_fake_control_plane(2);
        let a = argv(&["--project", "demo", "--name", "nightwatch", "--goal", "watch the suite", "--watch", "nightwatch"]);
        new(a, &Api::new(port).unwrap()).await.unwrap();
        server.join().unwrap();
        let requests = seen.lock().unwrap();
        assert_eq!(requests.len(), 2, "the goal's events are the control plane's; the CLI adds only the watch: {requests:?}");
        assert!(requests[0].starts_with("POST /v1/bots "));
        assert!(body_of(&requests[0]).get("no_events").is_none(), "a create sends no event flag: a bot's tasks wake it without a subscription");
        assert!(requests[1].starts_with("POST /v1/sessions/sess-1/subscriptions "), "the watch is added on top: {}", requests[1]);
        assert_eq!(body_of(&requests[1])["condition"], json!({"mode": "daily", "hour": 3, "minute": 0}));
    }

    #[test]
    fn a_bot_may_be_made_without_a_goal_and_a_bot_prints_a_dash_when_it_has_none() {
        let a = argv(&["--project", "demo", "--name", "nightwatch"]);
        assert!(a.check(NEW_FLAGS, NEW_REQUIRED).is_ok(), "neither --role nor --goal is required any more");
        let a = argv(&["--project", "demo", "--name", "nightwatch", "--goal", "one line"]);
        assert_eq!(new_body(&a).unwrap(), json!({"project": "demo", "name": "nightwatch", "goal": "one line"}), "a create carries the project, the name and the goal, no event flag");
        let e = argv(&["--project", "demo", "--name", "nightwatch", "--no-events"]).check(NEW_FLAGS, NEW_REQUIRED).unwrap_err().to_string();
        assert!(e.contains("no-events"), "the flag is gone and is refused by name: {e}");
        let a = argv(&["--project", "demo", "--role", "bot", "--name", "nightwatch", "--goal", "one line"]);
        assert_eq!((a.value("role"), a.value("goal")), (Some("bot"), Some("one line")), "--role and --goal are still taken when given");
        assert!(argv(&["--project", "demo"]).check(NEW_FLAGS, NEW_REQUIRED).is_err(), "a name is still required");

        assert_eq!(goal_or_dash(&json!({"goal": "daily: green"})), "daily: green");
        assert_eq!(goal_or_dash(&json!({"goal": null})), "-", "no goal prints a dash, not an empty column");
        assert_eq!(goal_or_dash(&json!({"goal": "   "})), "-");
        assert_eq!(goal_or_dash(&json!({})), "-", "an old control plane's answer without the field prints a dash");
    }

    #[test]
    fn a_goal_answer_prints_the_stored_line_and_any_notice_that_could_not_be_written() {
        let v = json!({"name": "heron", "session": "s1", "goal": "watch the suite", "session_notice_errors": ["bot \"heron\": the writer lease is held"]});
        assert_eq!(goal_report(&v), vec![
            "bot heron  session s1  goal watch the suite".to_owned(),
            "  not said in the bot's session: bot \"heron\": the writer lease is held".to_owned(),
        ]);
        let cleared = json!({"name": "heron", "session": "s1", "goal": null});
        assert_eq!(goal_report(&cleared), vec!["bot heron  session s1  goal -".to_owned()], "a cleared goal prints a dash, and no notice line is invented");
    }

    #[test]
    fn a_goal_line_or_an_explicit_clear_names_the_one_change() {
        assert_eq!(goal_text(Some("  watch the suite  "), false).unwrap(), "watch the suite");
        assert_eq!(goal_text(Some(""), false).unwrap(), "", "an empty line clears it");
        assert_eq!(goal_text(None, true).unwrap(), "", "--clear clears it");
        assert_eq!(goal_text(Some(""), true).unwrap(), "", "--clear with an empty line is one change");
        assert!(goal_text(Some("a goal"), true).is_err(), "a line and --clear are two changes");
        assert!(goal_text(None, false).is_err(), "no line and no --clear names no change");
    }
}
