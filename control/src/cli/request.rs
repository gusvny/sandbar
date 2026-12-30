#![allow(unreachable_pub)]
use std::path::Path;

use anyhow::Context as _;
use anyhow::bail;

use crate::cli::args::Args;
use crate::cli::paths::Paths;
use crate::store::{SessionRow, Store};
use sandbar_agent::history::{self, HistoryPolicy};
use sandbar_agent::request::{self, Entry};
use sandbar_agent::turn::session_history_policy;

const USAGE: &str = "usage: sandbar request <session> [--request N] [--verify]";

pub async fn session_transcript(store: &Store, id: &str) -> anyhow::Result<(SessionRow, Vec<Entry>, HistoryPolicy)> {
    let row = store.session(id)?.with_context(|| format!("session {id:?} is not known"))?;
    let path = row.path.as_deref().with_context(|| format!("session {id} has no transcript yet"))?;
    let entries = history::transcript_entries(Path::new(path)).await?;
    let policy = session_history_policy(row.history_window, row.history_refresh);
    Ok((row, entries, policy))
}

pub async fn verified(store: &Store, id: &str) -> anyhow::Result<request::Report> {
    let (_, entries, policy) = session_transcript(store, id).await?;
    Ok(request::verify(&entries, policy).await)
}

pub async fn shown(store: &Store, id: &str, n: usize) -> anyhow::Result<request::Shown> {
    let (_, entries, policy) = session_transcript(store, id).await?;
    request::shown(&entries, policy, n).await.map_err(|reason| anyhow::anyhow!("request {n}: {reason}"))
}

pub struct Command {
    pub session: String,
    pub request: Option<usize>,
    pub verify: bool,
}

pub fn command(a: &Args) -> anyhow::Result<Command> {
    a.check(&["request", "verify"], &[])?;
    let after_verify = a.value("verify").map(str::to_owned);
    let (session, verify) = match (a.pos(0).map(str::to_owned), after_verify.clone()) {
        (Some(session), _) => (session, a.has("verify")),
        (None, Some(session)) => (session, true),
        (None, None) => bail!("{USAGE}"),
    };
    if a.pos.len() > 1 || (a.pos.len() == 1 && a.has("verify") && after_verify.is_some()) {
        bail!("{USAGE} (one session id)");
    }
    let request = match a.value("request") {
        Some(value) => Some(value.parse::<usize>().with_context(|| format!("--request must be a request number, not {value:?}"))?),
        None => None,
    };
    Ok(Command { session, request, verify })
}

fn print_shown(shown: request::Shown, verify: bool) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(&shown.rebuilt.body)?);
    eprintln!("{}", shown.note());
    if verify && !shown.matches() {
        std::process::exit(1);
    }
    Ok(())
}

fn print_report(report: request::Report) {
    print!("{}", report.text());
    if !report.clean() {
        std::process::exit(1);
    }
}

pub async fn run(a: Args) -> anyhow::Result<()> {
    let Command { session: id, request: n, verify } = command(&a)?;
    let paths = Paths::new()?;
    let store = Store::open_read_only(&paths.home)?;
    if let Some(n) = n {
        return print_shown(shown(&store, &id, n).await?, verify);
    }
    if verify {
        print_report(verified(&store, &id).await?);
        return Ok(());
    }
    let (_, entries, _) = session_transcript(&store, &id).await?;
    let (records, unreadable) = request::records(&entries);
    print!("{}", request::listing(&records, &unreadable));
    if records.is_empty() && unreadable.is_empty() {
        return Ok(());
    }
    println!("settings frames:");
    print!("{}", request::frames_listing(&request::frames(&entries)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use sandbar_agent::transcript::chat_transcript_path;
    use crate::agent_runtime::SessionInfo;
    use crate::store::SessionMessageRow;
    use crate::test_dir;

    fn args(words: &[&str]) -> Args {
        Args::parse(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>()).unwrap()
    }

    fn row(id: &str, path: Option<&std::path::Path>) -> SessionRow {
        SessionRow {
            id: id.into(),
            project: "demo".into(),
            role: "assistant".into(),
            title: "Orca".into(),
            model: "deepseek-v4-flash".into(),
            thinking: "medium".into(),
            permission: "read-only".into(),
            created_at: "2026-12-05T00:00:00Z".into(),
            ended_at: None,
            agent_session: None,
            gateway_token_id: None,
            kind: "chat".into(),
            path: path.map(|p| p.to_string_lossy().into_owned()),
            bot_name: None,
            bot_goal: None,
            api_token_hash: None,
            history_window: None,
            history_refresh: None, ended_reason: None, reopened_as: None, handover: None, bot_goal_at: None,
        }
    }

    fn message(id: &str, n: i64, role: &str, text: &str) -> SessionMessageRow {
        SessionMessageRow {
            id: n,
            session_id: id.into(),
            at: "2026-12-05T00:00:00Z".into(),
            role: role.into(),
            text: text.into(),
            source: None,
            model: None,
            status: None,
            usage: None,
            turns: None,
            context: None,
            meter: None,
            history_cap: None,
            history_dropped: None,
            attachments: None,
            tool_calls: None,
            permission: None,
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_with_no_calls_verifies_clean_and_prints_nothing() {
        let home = test_dir("cli-request-clean");
        let store = Store::open(&home).unwrap();
        let id = "261205-c1ea";
        let legacy = row(id, None);
        store.insert_session(&legacy).unwrap();
        store.insert_session_message(&message(id, 0, "user", "hello")).unwrap();
        store.insert_session_message(&message(id, 0, "assistant", "hi")).unwrap();
        let stored = store.session(id).unwrap().unwrap();
        let path = sandbar_agent::transcript::migrate_session(&store, &home, &SessionInfo::from(&stored)).await.unwrap();
        assert_eq!(path, chat_transcript_path(&home, "demo", id));

        let report = verified(&store, id).await.unwrap();
        assert_eq!(report, request::Report::default());
        assert!(report.clean());
        assert_eq!(report.text(), "", "a session that made no model call says nothing");
        let (row, entries, policy) = session_transcript(&store, id).await.unwrap();
        assert_eq!((row.id.as_str(), entries.len(), policy), (id, 2, HistoryPolicy::default()));
        assert!(session_transcript(&store, "261205-none").await.is_err(), "an unknown session is refused");
        assert!(shown(&store, id, 1).await.is_err(), "there is no request to show");
        assert_eq!(request::listing(&request::records(&entries).0, &[]), "", "nothing recorded, nothing listed");
        let read_only = Store::open_read_only(&home).unwrap();
        assert!(verified(&read_only, id).await.unwrap().clean(), "the command reads the store read-only, with the control plane running or not");
    }

    #[test]
    fn a_recorded_request_is_listed_with_its_turn_call_kind_size_hash_items_and_stop() {
        let record = request::Record {
            position: 4,
            version: request::REQUEST_POLICY_VERSION,
            turn: "chat:261205-c2ea:7:0".into(),
            call: 2,
            kind: request::CALL_TURN.into(),
            settings: "frame".into(),
            items: vec![request::Item { id: "a".into(), sha256: "ha".into() }, request::Item { id: "b".into(), sha256: "hb".into() }],
            through: Some("b".into()),
            sha256: "0123456789abcdef0123".into(),
            bytes: 48_213,
            messages: 5,
            usage: None,
            stop: Some("toolUse".into()),
            raw_estimate: None,
            budget: None,
            data: Value::Null,
        };
        let text = request::listing(&[record.clone(), request::Record { kind: request::CALL_SUMMARY.into(), stop: None, ..record.clone() }], &[(9, "its v is missing".to_owned())]);
        assert_eq!(
            text,
            "1    chat:261205-c2ea:7:0               2     turn         48213  0123456789ab  2    toolUse  frame\n\
             2    chat:261205-c2ea:7:0               2     summary      48213  0123456789ab  2    -  frame\n\
             3    the transcript entry at 9 is unreadable: its v is missing\n"
        );
        let frame = request::Frame { system: Some("system prompt".into()), model: sandbar_agent::model::gateway_model("glm-5.3-flash", "http://127.0.0.1:8793", false, &Default::default()), thinking: rpi_ai::types::ThinkingLevel::Medium, tools: vec![Value::Null], max_tokens: 131_072, temperature: None };
        let used = request::FrameUse { sha256: "frame".into(), frame: frame.clone(), first_request: 2, requests: 1 };
        let frames = request::frames_listing(&[used.clone()]);
        assert_eq!(frames.matches('\n').count(), 1);
        for part in ["settings frame         first used by request 2", "1 request(s)  model glm-5.3-flash  thinking medium  max_tokens 131072  tools 1  system ", &format!("{}\n", request::short(&request::sha256_hex(b"system prompt")))] {
            assert!(frames.contains(part), "{frames:?} lacks {part:?}");
        }
        let bare = request::FrameUse { frame: request::Frame { system: None, ..frame }, first_request: 1, requests: 3, ..used };
        assert!(request::frames_listing(&[bare]).ends_with("tools 1  system -\n"));
    }

    #[test]
    fn the_command_takes_a_session_before_or_after_verify_a_request_number_and_verify() {
        let plain = command(&args(&["261205-c2ea"])).unwrap();
        assert_eq!((plain.session.as_str(), plain.request, plain.verify), ("261205-c2ea", None, false));
        let verified = command(&args(&["--verify", "261205-c2ea"])).unwrap();
        assert_eq!((verified.session.as_str(), verified.request, verified.verify), ("261205-c2ea", None, true), "the flag's parser takes the id after --verify as its value; it is the session");
        let after = command(&args(&["261205-c2ea", "--verify"])).unwrap();
        assert_eq!((after.session.as_str(), after.verify), ("261205-c2ea", true));
        let shown = command(&args(&["--verify", "261205-c2ea", "--request", "3"])).unwrap();
        assert_eq!((shown.session.as_str(), shown.request, shown.verify), ("261205-c2ea", Some(3), true));
        assert_eq!(command(&args(&["261205-c2ea", "--request=2"])).unwrap().request, Some(2));
        assert_eq!(command(&args(&["261205-c2ea", "--verify", "--request", "1"])).unwrap().request, Some(1));
        assert_eq!(command(&args(&["261205-c2ea", "--request", "0"])).unwrap().request, Some(0), "zero is parsed here and refused as a request number later");
        assert!(command(&args(&["261205-c2ea", "--request", "first"])).is_err());
        assert!(command(&args(&[])).is_err());
        assert!(command(&args(&["one", "two"])).is_err());
        assert!(command(&args(&["one", "--verify", "two"])).is_err(), "a session before and after the flag");
        assert!(command(&args(&["261205-c2ea", "--unknown"])).is_err());
        assert!(command(&args(&["--request", "2"])).is_err(), "a request number without a session");
    }

    #[test]
    fn a_report_prints_nothing_when_clean_and_its_lines_otherwise() {
        let clean = request::Report { requests: 3, matched: 3, not_rebuilt: vec![], differs: None };
        assert!(clean.clean());
        assert_eq!(clean.text(), "");
        let versioned = request::Report { requests: 3, matched: 2, not_rebuilt: vec!["request 1 (turn t, call 1) was recorded under request policy v2; this build rebuilds v1".to_owned()], differs: None };
        assert!(!versioned.clean(), "a request under another policy is reported and keeps the session from verifying clean");
        assert_eq!(versioned.text(), "request 1 (turn t, call 1) was recorded under request policy v2; this build rebuilds v1\n");
        let drifted = request::Report { requests: 3, matched: 1, differs: Some("request 2 (turn t, call 1) differs: item 1, the sandbar.context entry `c`, differs: what it projects to changed (a then, b now)".to_owned()), ..Default::default() };
        assert!(!drifted.clean());
        assert_eq!(drifted.text().lines().count(), 1, "the first request that differs is named and the verification stops there");
    }
}
