//! Headless scenarios: the same `state/` reducers and `api/` client the window uses, driven
//! step by step against the real API, printing a transcript. Each ends with PASS/FAIL lines.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::api::Client;
use crate::model::*;
use crate::state::*;
use crate::strings;

pub fn run(name: &str, api: &str) -> i32 {
    let client = Client::new(api);
    let cfg_path = std::env::temp_dir().join("sandbar-ui-headless-ui.json");
    let cfg = std::fs::read_to_string(&cfg_path).map(|t| UiConfig::parse(&t)).unwrap_or_default();
    let mut d = Driver { state: AppState { cfg, ..Default::default() }, client, cfg_path, log: Vec::new() };
    let started = Instant::now();
    d.step(Msg::Start);
    let ok = match name {
        "chat" => chat(&mut d),
        "task" => task(&mut d, false),
        "reject" => task(&mut d, true),
        "files" => files(&mut d),
        other => {
            d.say(format!("unknown scenario {other:?}; known: chat, task, files, reject"));
            false
        }
    };
    let _ = started;
    let mut out = std::io::stdout().lock();
    for l in &d.log {
        let _ = writeln!(out, "{l}");
    }
    let verdict = if ok { "PASS" } else { "FAIL" };
    let _ = writeln!(out, "{verdict} {name}");
    let _ = writeln!(out, "PASS={}/1", if ok { 1 } else { 0 });
    if ok {
        0
    } else {
        1
    }
}

struct Driver {
    state: AppState,
    client: Client,
    cfg_path: PathBuf,
    log: Vec<String>,
}

impl Driver {
    fn say(&mut self, s: impl AsRef<str>) {
        let s = s.as_ref();
        self.log.push(format!("[{}] {s}", strings::clock(&chrono::Local::now().to_rfc3339())));
        eprintln!("[{}] {s}", strings::clock(&chrono::Local::now().to_rfc3339()));
    }

    /// Reduce one action and everything it asks for, synchronously; the event long-poll is
    /// left to `poll_events`.
    fn step(&mut self, action: Msg) {
        // FIFO: a stream's frames reach the reducer in the order they arrived.
        let mut queue = std::collections::VecDeque::from([action]);
        let mut sink: Vec<Msg> = Vec::new();
        let mut steps = 0;
        while let Some(a) = queue.pop_front() {
            steps += 1;
            if steps > 500 {
                self.log.push("runaway effects".into());
                return;
            }
            for e in reduce(&mut self.state, a) {
                if matches!(e, Effect::PollEvents(_)) {
                    continue;
                }
                let cfg = self.state.cfg.clone();
                let next = perform(&e, &self.client, &self.cfg_path, &cfg, &mut |x| sink.push(x));
                queue.push_back(next);
            }
            queue.extend(sink.drain(..));
        }
    }

    /// One long-poll of the event stream; refreshes whatever it touches.
    fn poll_events(&mut self) -> Result<EventsPage, String> {
        let since = self.state.since;
        let page = self.client.events(since).map_err(|e| e.to_string())?;
        self.step(Msg::EventsLoaded(Ok(page.clone())));
        Ok(page)
    }

    /// Refresh tasks and open task tabs until `cond` holds or the time is up.
    fn wait_until(&mut self, what: &str, timeout: Duration, mut cond: impl FnMut(&AppState) -> bool) -> bool {
        let started = Instant::now();
        loop {
            self.step(Msg::Tick);
            if cond(&self.state) {
                return true;
            }
            if started.elapsed() > timeout {
                self.say(format!("timed out waiting for {what}"));
                return false;
            }
            let _ = self.poll_events();
            std::thread::sleep(Duration::from_secs(2));
        }
    }

}

fn projects_ready(d: &mut Driver) -> Option<Project> {
    if d.state.projects.is_empty() {
        d.step(Msg::ProjectsLoaded(load_projects(&d.client)));
    }
    let p = d.state.selected_project().cloned();
    if p.is_none() {
        d.say("no project is registered with sandbar");
    }
    p
}

fn chat(d: &mut Driver) -> bool {
    let Some(p) = projects_ready(d) else { return false };
    let role = p.roles().first().cloned().unwrap_or_default();
    if role.is_empty() {
        d.say(format!("project {} declares no role", p.id));
        return false;
    }
    d.step(Msg::NewSession(p.id.clone(), role.clone()));
    let session = d.state.chat(&p.id).session_id.clone();
    let Some(sid) = session else {
        d.say(format!("session refused: {}", d.state.chat(&p.id).hint.unwrap_or_default()));
        return false;
    };
    d.say(format!("session {sid} opened with role {role}"));
    let text = "Reply with exactly the word pong and nothing else. Do not use any tools.";
    d.step(Msg::SetDraft(p.id.clone(), text.into()));
    let t0 = Instant::now();
    d.step(Msg::SendDraft(p.id.clone()));
    let c = d.state.chat(&p.id);
    let Some(ChatItem::Assistant { parts, status, usage, turns, .. }) = c.items.last() else {
        d.say("no assistant message was stored");
        return false;
    };
    let text = assistant_text(parts);
    let tools: Vec<&ToolRow> = assistant_tools(parts).collect();
    d.say(format!("turn ended with status {} in {}", status.clone().unwrap_or_default(), strings::duration(t0.elapsed().as_secs_f64())));
    d.say(format!("final text: {}", text.trim()));
    for (i, tool) in tools.iter().enumerate() {
        d.say(format!("tool row {i}: {} ({}) {} -> {}", tool.name, if tool.ended() { "end" } else { "open" }, strings::short(&tool.arg, 100), strings::short(tool.result.as_deref().unwrap_or(""), 100)));
    }
    d.say(format!("usage: {}", usage.as_ref().and_then(strings::tokens).unwrap_or_default()));
    let _ = turns;
    let ok = status.as_deref() == Some("done") && !text.trim().is_empty() && !c.streaming;
    d.say(format!("session busy flag after the turn: {}", c.streaming));
    d.step(Msg::EndSession(sid.clone()));
    ok
}

fn task(d: &mut Driver, reject: bool) -> bool {
    let Some(p) = projects_ready(d) else { return false };
    let workflows = p.workflows();
    let wf = workflows.iter().find(|w| w.asks_approval()).map(|w| w.key.clone()).or_else(|| workflows.first().map(|w| w.key.clone()));
    let Some(wf) = wf else {
        d.say(format!("project {} defines no runnable workflow", p.id));
        return false;
    };
    let title = if reject { "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests." } else { "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests." };
    let desc = "Make div in calc.py return a / b as a float. Keep the tests exactly as they are and change nothing else.";
    d.step(Msg::OpenSheet(Sheet::NewTask { title: title.into(), desc: desc.into(), workflow: Some(wf.clone()), error: None }));
    d.step(Msg::SheetSubmit);
    let open_tabs: Vec<String> = d.state.tabs.get(&p.id).map(|t| t.iter().filter_map(|x| match x {
        CentreTab::Task(id) => Some(id.clone()),
        _ => None,
    }).collect::<Vec<String>>()).unwrap_or_default();
    let Some(id) = open_tabs.first().cloned() else {
        d.say(format!("task refused: {}", d.state.notice.as_ref().map(|n| n.text.clone()).unwrap_or_default()));
        return false;
    };
    d.say(format!("task {id} opened with workflow {wf}"));
    let waiting = d.wait_until("the task to wait for approval", Duration::from_secs(900), |s| s.task(&id).is_some_and(|t| t.state == "awaiting_ruling" || !t.is_open()));
    let Some(t) = d.state.task(&id) else { return false };
    if !t.is_open() {
        let tt = d.state.task_tabs.get(&id).cloned().unwrap_or_default();
        d.say(format!("task closed before approval as {} ({})", t.close_state.clone().unwrap_or_default(), tt.reason().unwrap_or_default()));
        for a in &tt.activities {
            d.say(format!("  step {} {} attempt {} {}", a.kind, a.status.clone().unwrap_or_default(), a.attempt.unwrap_or(1), a.reason.clone().unwrap_or_default()));
        }
        return false;
    }
    if !waiting {
        return false;
    }
    d.say(format!("state: {} (waiting for your approval)", t.state));
    let detail = d.state.task_tabs.get(&id).and_then(|tt| tt.detail.clone()).unwrap_or_default();
    let approval = detail.task.approval.clone().or(t.approval.clone()).unwrap_or_default();
    for c in &approval.changes {
        d.say(format!("changes in {} ({}): +{} −{} in {} file(s)", c.repo, c.branch, c.additions, c.deletions, c.files.len()));
        for f in &c.files {
            d.say(format!("  {} +{} −{}", f.path, f.additions, f.deletions));
        }
        if let Some(Ok(diff)) = d.state.task_tabs.get(&id).and_then(|tt| tt.diffs.get(&c.repo)) {
            d.say(format!("diff of {} is {} lines", c.repo, diff.lines().count()));
        }
    }
    for v in &approval.verifications {
        d.say(format!("check {}: {}", v.get("id").and_then(|x| x.as_str()).unwrap_or(""), v.get("status").and_then(|x| x.as_str()).unwrap_or("")));
    }
    if reject {
        d.step(Msg::Reject(id.clone(), "wrong approach: the tests must change too".into()));
    } else {
        d.step(Msg::Approve(id.clone()));
    }
    let tt = d.state.task_tabs.get(&id).cloned().unwrap_or_default();
    if let Some(e) = tt.error {
        d.say(format!("decision refused: {e}"));
        return false;
    }
    let closed = d.wait_until("the task to close", Duration::from_secs(300), |s| s.task(&id).is_some_and(|t| !t.is_open()));
    let Some(t) = d.state.task(&id) else { return false };
    let close = t.close_state.clone().unwrap_or_default();
    d.say(format!("closed as {close}{}", tt.reason().map(|r| format!(": {r}")).unwrap_or_default()));
    for a in &tt.activities {
        d.say(format!("step {} {} attempt {} {}", a.kind, a.status.clone().unwrap_or_default(), a.attempt.unwrap_or(1), strings::duration(a.elapsed_s.unwrap_or(0.0))));
    }
    let _ = closed;
    if reject { close == "canceled" && tt.rejected == Some(true) } else { close == "completed" }
}

fn files(d: &mut Driver) -> bool {
    let Some(p) = projects_ready(d) else { return false };
    d.step(Msg::ShowRail(RailTab::Files));
    let repos = p.repositories();
    if repos.is_empty() {
        d.say(format!("project {} declares no repository", p.id));
        return false;
    }
    let mut ok = true;
    for repo in &repos {
        let st = d.state.files.repos.get(repo).and_then(|r| r.status.clone());
        let listing = d.state.files.repos.get(repo).and_then(|r| r.listings.get("").cloned()).unwrap_or_default();
        let branch = st.as_ref().and_then(|s| s.branch.clone()).unwrap_or_default();
        let changed = st.as_ref().map(|s| s.entries.len()).unwrap_or(0);
        d.say(format!("repository {repo} on branch {branch}, {changed} changed; root lists {} entries", listing.len()));
        d.say(format!("  {}", listing.iter().map(|e| e.name.clone()).collect::<Vec<_>>().join(" ")));
        if listing.is_empty() {
            ok = false;
        }
    }
    let repo = repos[0].clone();
    let listing = d.state.files.repos.get(&repo).and_then(|r| r.listings.get("").cloned()).unwrap_or_default();
    let Some(file) = listing.iter().find(|e| e.kind == "file").map(|e| e.name.clone()) else {
        d.say("no file to open in the first repository");
        return false;
    };
    d.step(Msg::OpenTab(p.id.clone(), CentreTab::File { repo: repo.clone(), path: file.clone() }));
    match d.state.files.tabs.get(&CentreTab::File { repo: repo.clone(), path: file.clone() }.key()).map(|t| t.content.clone()) {
        Some(Ok(text)) => {
            let first = text.lines().next().unwrap_or("");
            d.say(format!("opened {repo}/{file}: {} bytes, first line: {}", text.len(), first));
            ok &= !first.is_empty();
        }
        Some(Err(e)) => {
            d.say(format!("opened {repo}/{file}: notice {e}"));
            ok = false;
        }
        None => {
            d.say("file tab never loaded");
            ok = false;
        }
    }
    let _ = std::io::stdout().flush();
    ok
}
