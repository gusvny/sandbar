use super::*;

pub const HANDOVER_INSTRUCTION: &str = "Someone takes over from you. The next round of this task starts with a new agent that has none \
 of your context: it gets the ticket, the review's findings, the record's facts (files changed, checks run and their results, findings \
 and their answers), and what you write here. Your report is its memory of this round — write it as a hand-over, not as a log.\n\
- State of the work: what is done and what is not; what you verified and how (the commands and their results); what you did not verify, and why.\n\
- What the tree does not show: why the change has this shape; the dead ends you tried and why they were wrong; what looks wrong but is not; the thing the next person would trip over.\n\
- What is next: the one thing to do first, and what to leave alone.\n\
- Honest over tidy: 'I did not finish X because Y' hands over better than 'done'.\n\
Short enough to be read: the facts in a few lines, the reasoning only where it saves the next person an hour.\n\
Write the hand-over in the report's `summary` field; the structured fields (`verified`, `not_verified`, `finding_answers`) stay as they are.";

pub const HANDOVER_LEAD: &str = "The previous round's report follows, verbatim; after it, the record's facts (files changed, checks run and their results, findings and their answers). Where the narrative and the record disagree, trust the record.";

pub const NOTES_LEAD: &str = "Notes added to this task (added work, not part of the original brief; each takes effect from the round after it was written):";

const RECORD_LEAD: &str = "The record's facts (read from the task's rows and the worktrees; nobody wrote them):";
const REPORT_LISTS: &[&str] = &["files_changed", "verified", "not_verified", "open_questions", "finding_answers"];
const REPORT_NOT_SHOWN: &[&str] = &["summary", "status", "cause"];
const COUNTED_FILES_LIMIT: usize = 1000;
const COMMIT_SEARCH_DEPTH: usize = 5000;

fn word(value: Option<&Value>, none: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| none.to_owned())
}

fn first_line(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str)?.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_owned)
}

fn previous_round<'a>(record: &'a Value, round: i64) -> Option<&'a Value> {
    record
        .get("rounds")?
        .as_array()?
        .iter()
        .rev()
        .find(|r| r.get("round").and_then(Value::as_i64).is_some_and(|n| n < round))
}

fn notes_opening(record: &Value) -> String {
    let Some(notes) = record.get("notes").and_then(Value::as_array).filter(|items| !items.is_empty()) else { return String::new() };
    let mut out = String::from(NOTES_LEAD);
    for note in notes {
        out.push_str(&format!("\n- {} at {}: {}", word(note.get("actor"), "unknown"), word(note.get("at"), "unknown"), word(note.get("text"), "")));
    }
    out.push_str("\n\n");
    out
}

fn handover_opening(record: &Value, task: &str, round: i64, worktrees: &[RepoTarget]) -> String {
    let notes = notes_opening(record);
    let Some(previous) = previous_round(record, round) else { return notes };
    let number = previous.get("round").and_then(Value::as_i64).unwrap_or(round - 1);
    let mut out = String::new();
    match previous.get("report").filter(|r| r.is_object()) {
        Some(report) => {
            out.push_str(HANDOVER_LEAD);
            out.push_str(&format!("\n\nAgent round {number} reported (status {}):\n{}\n\n", word(previous.get("status"), "unknown"), report_verbatim(report)));
        }
        None => out.push_str(&format!("Agent round {number} left no report: {}\n\n", no_report_reason(previous))),
    }
    out.push_str(&notes);
    out.push_str(RECORD_LEAD);
    out.push_str("\n\n");
    out.push_str(&files_changed_facts(task, previous, number, worktrees));
    out.push_str("\n\n");
    out.push_str(&checks_facts(record));
    out.push_str("\n\n");
    out.push_str(&findings_facts(record));
    out
}

fn report_verbatim(report: &Value) -> String {
    let summary = report.get("summary").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| "none".to_owned());
    let mut out = format!("summary:\n{summary}");
    for key in REPORT_LISTS {
        out.push_str(&format!("\n\n{key}:"));
        match report.get(*key).and_then(Value::as_array).filter(|items| !items.is_empty()) {
            Some(items) => {
                for item in items {
                    out.push_str(&format!("\n- {}", list_item(item)));
                }
            }
            None => out.push_str("\n- none"),
        }
    }
    if let Some(run) = report.get("tests_run").and_then(Value::as_array) {
        let same = report.get("verified").and_then(Value::as_array) == Some(run);
        out.push_str(if same { "\n\ntests_run: the same lines as verified" } else { "\n\ntests_run:" });
        if !same && run.is_empty() {
            out.push_str("\n- none");
        }
        if !same {
            for item in run {
                out.push_str(&format!("\n- {}", list_item(item)));
            }
        }
    }
    if let Some(fields) = report.as_object() {
        for (key, value) in fields {
            if REPORT_NOT_SHOWN.contains(&key.as_str()) || REPORT_LISTS.contains(&key.as_str()) || key == "tests_run" {
                continue;
            }
            out.push_str(&format!("\n\n{key}: {value}"));
        }
    }
    out
}

fn list_item(item: &Value) -> String {
    if let Some(text) = item.as_str() {
        return text.trim().to_owned();
    }
    if let Some(answer) = item.as_object().filter(|o| o.contains_key("disposition")) {
        return format!("{} — {} — {}", word(answer.get("title"), "untitled"), word(answer.get("disposition"), "no disposition"), word(answer.get("reason"), "no reason"));
    }
    item.to_string()
}

fn no_report_reason(previous: &Value) -> String {
    first_line(previous.get("reason"))
        .or_else(|| first_line(previous.pointer("/report/wait_reason")))
        .or_else(|| first_line(previous.pointer("/report/error")))
        .or_else(|| first_line(previous.pointer("/report/summary")))
        .unwrap_or_else(|| format!("its row records status {} and no reason", word(previous.get("status"), "none")))
}

fn files_changed_facts(task: &str, previous: &Value, number: i64, worktrees: &[RepoTarget]) -> String {
    let mut out = format!("Files changed by agent round {number}:");
    if worktrees.is_empty() {
        out.push_str("\n- none: no worktree is declared");
        return out;
    }
    for repo in worktrees {
        out.push_str(&format!("\n- {}:", repo.id));
        out.push_str(&worktree_files(task, previous, repo));
    }
    out
}

fn short_sha(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

fn commit_place(wt: &Path, commit: &str, head: &str) -> String {
    if commit == head {
        return "HEAD of this worktree".to_owned();
    }
    let subject = git(wt, &["log", "-1", "--format=%s"]).unwrap_or_default();
    let named = |before: &str, after: &str| if subject.is_empty() { String::new() } else { format!("{before}{subject}{after}") };
    if git(wt, &["merge-base", "--is-ancestor", commit, head]).is_ok() {
        let on_top = git(wt, &["rev-list", "--count", &format!("{commit}..{head}")]).ok().and_then(|n| n.trim().parse::<u64>().ok()).unwrap_or(0);
        format!("HEAD {} is {} on top of it{}", short_sha(head), counted(on_top, "commit"), named(": ", ""))
    } else {
        format!("not in the history of HEAD {}{}", short_sha(head), named(" (", ")"))
    }
}

fn counted(n: u64, thing: &str) -> String {
    if n == 1 { format!("1 {thing}") } else { format!("{n} {thing}s") }
}

fn round_commit(wt: &Path, task: &str, previous: &Value) -> Option<(String, bool)> {
    let row = previous.get("commit").and_then(Value::as_str).filter(|c| !c.is_empty());
    if let Some(c) = row {
        if let Ok(full) = git(wt, &["rev-parse", "--verify", "--quiet", &format!("{c}^{{commit}}")]) {
            return Some((full, true));
        }
    }
    if !message_searched(previous) {
        return None;
    }
    let wanted = git_cleanup_default(&commit_message(task, previous.get("report")?));
    let log = git(wt, &["log", "-n", &COMMIT_SEARCH_DEPTH.to_string(), "--format=%H%x1f%B%x1e"]).ok()?;
    log.split('\x1e').find_map(|entry| {
        let (sha, body) = entry.split_once('\x1f')?;
        (git_cleanup_default(body) == wanted).then(|| (sha.trim().to_owned(), false))
    })
}

fn message_searched(previous: &Value) -> bool {
    previous.get("commit").and_then(Value::as_str).is_some_and(|c| !c.is_empty())
        && word(previous.get("status"), "") == "done"
        && previous.get("report").is_some_and(|r| r.is_object())
}

fn git_cleanup_default(message: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in message.lines() {
        let line = line.trim_end();
        if line.starts_with('#') || (line.is_empty() && lines.last().is_some_and(|last| last.is_empty())) {
            continue;
        }
        lines.push(line);
    }
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn worktree_files(task: &str, previous: &Value, repo: &RepoTarget) -> String {
    let wt = Path::new(&repo.worktree);
    let Ok(head) = git(wt, &["rev-parse", "HEAD"]) else {
        return format!("\n  HEAD of {} could not be read", repo.worktree);
    };
    let row_commit = previous.get("commit").and_then(Value::as_str).filter(|c| !c.is_empty());
    let mut out = String::new();
    if let Some((c, on_row)) = round_commit(wt, task, previous) {
        let place = commit_place(wt, &c, &head);
        let how = match on_row {
            true => place,
            false => format!("found by the round's commit message, the row's one commit being another repository's; {place}"),
        };
        out.push_str(&format!("\n  its commit {} ({how}; git diff --numstat {}^..{}):", short_sha(&c), short_sha(&c), short_sha(&c)));
        out.push_str(&numstat_lines(wt, &format!("{c}^"), &c));
    } else {
        out.push_str(&no_commit_line(previous, row_commit));
    }
    let uncommitted = uncommitted_lines(wt);
    if !uncommitted.is_empty() {
        out.push_str("\n  uncommitted in the worktree now:");
        out.push_str(&uncommitted);
    }
    out
}

fn no_commit_line(previous: &Value, row_commit: Option<&str>) -> String {
    let status = word(previous.get("status"), "");
    match row_commit {
        Some(c) if message_searched(previous) => format!(
            "\n  no commit of this round in this repository: the row's one commit {} is not in it, and no commit in its history carries the round's message",
            short_sha(c)
        ),
        Some(c) => format!("\n  no commit of this round in this repository: the row's one commit {} is not in it", short_sha(c)),
        None if status == "done" => {
            if let Some(staged) = previous.get("report").and_then(|r| r.get("staged")).and_then(Value::as_array) {
                let staged: Vec<&str> = staged.iter().filter_map(Value::as_str).collect();
                return format!(
                    "\n  no commit on its row: the round resolved a rebase that was under way, and such a round commits nothing: the rebase's own commit carries the resolution ({})",
                    if staged.is_empty() { "the round staged each resolved path itself".to_owned() } else { format!("the control plane staged what the round left unstaged: {}", staged.join(", ")) }
                );
            }
            let ready = previous.get("report").and_then(|r| r.get("no_change")).and_then(Value::as_str) == Some("ready");
            if ready {
                "\n  no commit on its row: the round ended done and the tree needed no change (the tree already held the resolution; nothing to change)".to_owned()
            } else {
                "\n  no commit on its row: the round ended done, and the control plane commits a done round's changes itself, so it changed nothing".to_owned()
            }
        }
        None => format!(
            "\n  no commit on its row (the control plane commits only a round that ended done; {})",
            if status.is_empty() { "its row has no status yet".to_owned() } else { format!("this round's status is {status}") }
        ),
    }
}

fn numstat_lines(wt: &Path, from: &str, to: &str) -> String {
    match git(wt, &["-c", "core.quotepath=false", "diff", "--numstat", from, to]) {
        Ok(text) => file_lines(&numstat_files(&text)),
        Err(e) => format!("\n  could not be read: {e}"),
    }
}

fn numstat_files(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let added = fields.next()?;
            let deleted = fields.next()?;
            let path = fields.next()?.trim().trim_start_matches('"');
            Some((path.to_owned(), counts(added, deleted)))
        })
        .collect()
}

fn counts(added: &str, deleted: &str) -> String {
    match (added.trim().parse::<u64>(), deleted.trim().parse::<u64>()) {
        (Ok(a), Ok(d)) => format!("+{a} -{d}"),
        _ => "binary".to_owned(),
    }
}

fn file_lines(files: &[(String, String)]) -> String {
    if files.is_empty() {
        return "\n  none".to_owned();
    }
    let mut out = String::new();
    for (path, counts) in files.iter().take(COUNTED_FILES_LIMIT) {
        out.push_str(&format!("\n  {path} {counts}"));
    }
    let rest = &files[COUNTED_FILES_LIMIT.min(files.len())..];
    if !rest.is_empty() {
        out.push_str(&format!("\n  … and {} more, without counts:", rest.len()));
        for (path, _) in rest {
            out.push_str(&format!("\n  {path}"));
        }
    }
    out
}

fn uncommitted_lines(wt: &Path) -> String {
    let mut files = git(wt, &["-c", "core.quotepath=false", "diff", "--numstat", "--no-renames", "HEAD"])
        .map(|text| numstat_files(&text))
        .unwrap_or_default();
    let untracked = git(wt, &["-c", "core.quotepath=false", "ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
    for path in untracked.lines().map(str::trim).filter(|p| !p.is_empty()) {
        files.push((path.to_owned(), new_file_counts(&wt.join(path))));
    }
    if files.is_empty() { String::new() } else { file_lines(&files) }
}

fn new_file_counts(path: &Path) -> String {
    match std::fs::read(path) {
        Ok(bytes) if bytes.contains(&0) => "binary".to_owned(),
        Ok(bytes) => format!("+{} -0", String::from_utf8_lossy(&bytes).lines().count()),
        Err(_) => "unreadable".to_owned(),
    }
}

fn checks_facts(record: &Value) -> String {
    let mut out = String::from("Checks run, oldest first:");
    let checks = record.get("checks").and_then(Value::as_array).cloned().unwrap_or_default();
    if checks.is_empty() {
        out.push_str("\n- none: no verification has run yet");
        return out;
    }
    for check in &checks {
        let repo = check.get("repo").and_then(Value::as_str).filter(|r| !r.is_empty()).map(|r| format!(" (repository {r})")).unwrap_or_default();
        out.push_str(&format!("\n- {}{repo}: {}", word(check.get("item"), "?"), word(check.get("verdict"), "unknown")));
        if let Some(reason) = first_line(check.get("reason")) {
            out.push_str(&format!(" — {reason}"));
        }
        for finding in check.get("findings").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
            let line = finding.get("line").and_then(Value::as_u64).filter(|l| *l > 0).map(|l| format!(":{l}")).unwrap_or_default();
            let excerpt = word(finding.get("excerpt").or_else(|| finding.get("detail")), "");
            let excerpt = if excerpt.is_empty() { String::new() } else { format!(" ({excerpt})") };
            let rule = finding.get("rule").or_else(|| finding.get("title")).and_then(Value::as_str).unwrap_or("finding");
            out.push_str(&format!("\n    - {}{} {rule}{excerpt}", word(finding.get("file"), "?"), line));
        }
    }
    out
}

fn findings_facts(record: &Value) -> String {
    let mut out = String::from("Findings, by review round (one title is one finding):");
    let reviews = record.get("reviews").and_then(Value::as_array).cloned().unwrap_or_default();
    if reviews.is_empty() {
        out.push_str("\n- none: no review round has run");
        return out;
    }
    for review in &reviews {
        let round = format!("review round {} ({}):", review.get("round").and_then(Value::as_i64).unwrap_or(0), word(review.get("status"), "unknown"));
        let findings = review.get("findings").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
        if findings.is_empty() {
            out.push_str(&format!("\n- {round} no findings"));
            continue;
        }
        for finding in findings {
            let blocking = if finding.get("blocking").and_then(Value::as_bool).unwrap_or(false) { "blocking" } else { "non-blocking" };
            let file = finding
                .get("file")
                .and_then(Value::as_str)
                .filter(|f| !f.is_empty())
                .map(|f| format!("{}:{}", f, finding.get("line").and_then(Value::as_u64).unwrap_or(0)))
                .unwrap_or_else(|| "-".to_owned());
            out.push_str(&format!("\n- {round} [{blocking}] {} — {file} — {} — {}", word(finding.get("title"), "untitled"), finding_status(finding), finding_answer(finding)));
            for key in ["detail", "reproduction"] {
                if let Some(line) = first_line(finding.get(key)) {
                    out.push_str(&format!("\n    {key}: {line}"));
                }
            }
        }
    }
    out
}

fn finding_status(finding: &Value) -> String {
    let rounds = finding
        .get("rounds")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_i64).map(|n| n.to_string()).collect::<Vec<_>>().join(", "))
        .unwrap_or_default();
    match word(finding.get("status"), "open").as_str() {
        "resolved" => format!("status: resolved (review round {} did not report it again)", finding.get("resolved_round").and_then(Value::as_i64).unwrap_or(0)),
        "re-reported" => format!("status: re-reported (reported again after a rework; review rounds {rounds})"),
        other => format!("status: {other}"),
    }
}

fn finding_answer(finding: &Value) -> String {
    let Some(disposition) = finding.get("disposition").and_then(Value::as_str).filter(|d| !d.trim().is_empty()) else {
        return "unanswered".to_owned();
    };
    let reason = word(finding.get("answer"), "no reason given");
    match finding.get("answer_round").and_then(Value::as_i64) {
        Some(round) => format!("answered in agent round {round}: {disposition} — {reason}"),
        None => format!("answered: {disposition} — {reason}"),
    }
}

fn git_rule(rebase_resolution: bool) -> &'static str {
    if rebase_resolution {
        "- Never run \"git commit\", \"git rebase --continue\", \"git push\" or any other git command that changes history or remotes. `git add` is yours for one step only, the last one: staging each resolved path, as the brief below says. The control plane commits for you.\n"
    } else {
        "- Never run \"git commit\", \"git add\", \"git push\" or any other git command that changes history or remotes. The control plane commits for you.\n"
    }
}

struct PriorHistory {
    messages: Vec<rpi_agent::AgentMessage>,
    reason: String,
}

fn should_resume_history(input: &AgentIn) -> bool {
    input.resume && !input.rework && !input.rebase_resolution && input.round > 1
}

fn continuation_note(reason: &str, prior_round: i64) -> String {
    format!(
        "Previous attempt (agent round {prior_round}) stopped due to an external interruption or budget stop: {reason}. \
         Worktree files and uncommitted changes were kept as they were, and your conversation above is that attempt's own history, unchanged. \
         Inspect current git status and git diff first, then continue the unfinished plan without redoing completed steps."
    )
}

async fn prior_messages_from(path: &Path) -> Result<Vec<rpi_agent::AgentMessage>, String> {
    let entries = crate::history::transcript_entries(path).await.map_err(|e| e.to_string())?;
    if entries.is_empty() {
        return Err("the prior transcript is missing or empty".to_owned());
    }
    let options = rpi_harness::session::context::SessionContextBuildOptions {
        entry_transforms: vec![Arc::new(|entries: &[rpi_harness::session::types::Entry]| crate::history::apply_edits(entries.to_vec()))],
        entry_projectors: crate::history::entry_projectors(),
    };
    let messages = rpi_harness::session::context::build_session_context(&entries, &options).messages;
    if !messages.iter().any(|m| matches!(m, rpi_agent::AgentMessage::User(_))) {
        return Err("the prior transcript holds no user message".to_owned());
    }
    Ok(messages)
}

async fn load_prior_history(data_dir: &Path, input: &AgentIn, record: &Value) -> Option<PriorHistory> {
    if !should_resume_history(input) {
        return None;
    }
    let prior_round = input.round - 1;
    let path = task_round_transcript_path(data_dir, &input.task, "agent", prior_round);
    match prior_messages_from(&path).await {
        Ok(messages) => {
            let reason = previous_round(record, input.round)
                .map(no_report_reason)
                .unwrap_or_else(|| "the earlier attempt recorded no reason".to_owned());
            Some(PriorHistory { messages, reason })
        }
        Err(why) => {
            eprintln!("[agent] task {} round {} starts with a fresh conversation: prior transcript {} was not reused ({why})", input.task, input.round, path.display());
            None
        }
    }
}

fn prompt(input: &AgentIn, plan: &[PlanRepo], cwd: &Path, opening: &str) -> String {
    let opening = if opening.is_empty() { String::new() } else { format!("{opening}\n\n") };
    let checks = input.checks_summary.as_deref().filter(|s| !s.trim().is_empty()).map(|s| format!("{s}\n\n")).unwrap_or_default();
    format!(
        "You are working on one ticket for the sandbar ticket engine.\n\
         Workspace (current directory): {}\n\
         Ticket: {}\n\n\
         Repository worktrees on this host:\n{}\n\n\
         Rules:\n\
         - Do the work described below in this task's worktrees only (the repository worktrees listed above).\n\
         {git_rule}\
         - Verify your change by running the project's gate (see the workspace README), and nothing beyond what the ticket needs.\n\
         - Finish with exactly one call to the final_report tool. Set status to \"blocked\" if the task cannot be done honestly.\n\
         - When the brief lists review findings, fix the blocking ones and answer every finding in finding_answers (fixed, or not a problem, with the reason).\n\
         - In final_report, name in verified every check you ran (the command and its result, scope included); name in not_verified what you did not run and why. \"Tests pass\" without scope is not a receipt. Hands-on checks (front-end views, sandbox round-trip, the Dock) are not yours: say \"not verified: needs the host\" and move on.\n\
         Report files_changed truthfully; the control plane checks the tree itself.\n\n\
         {handover}\n\n\
         {opening}\
         {checks}\
         {verifications}\
         Ticket spec:\n{spec}",
        cwd.display(),
        input.task,
        repository_brief(plan, cwd),
        git_rule = git_rule(input.rebase_resolution),
        handover = HANDOVER_INSTRUCTION,
        opening = opening,
        checks = checks,
        verifications = verification_brief(input),
        spec = input.spec,
    )
}

pub async fn run_round<S: SessionStore, G: Gateway>(c: &Ctx<S, G>, input: &AgentIn, token: impl Into<Bearer>, round: i64, heartbeat: Option<&dyn Heartbeat>) -> anyhow::Result<RoundOut> {
    run_round_with_tools(c, input, token, round, heartbeat, |_| Vec::new()).await
}

pub async fn run_round_with_tools<S: SessionStore, G: Gateway>(c: &Ctx<S, G>, input: &AgentIn, token: impl Into<Bearer>, round: i64, heartbeat: Option<&dyn Heartbeat>, extra_tools: impl FnOnce(&Arc<Jobs>) -> Vec<Arc<dyn rpi_agent::AgentTool>> + Send + 'static) -> anyhow::Result<RoundOut> {
    let token: Bearer = token.into();
    let stop_path = PathBuf::from(&input.run_dir).join("stop");
    let _ = fs::remove_file(&stop_path);
    let plan = plan_repos(input);
    let conflicted = if input.rebase_resolution { unmerged_at_start(&plan)? } else { BTreeMap::new() };
    let record = c.store.task_record(&input.task)?;
    prepare_worktrees(&plan, input.resume)?;
    let Some(first) = plan.first() else { bail!("no repository declared") };
    let cwd = PathBuf::from(&first.target.worktree);
    let handover = if round > 1 {
        let worktrees: Vec<RepoTarget> = plan.iter().map(|r| r.target.clone()).collect();
        handover_opening(&record, &input.task, round, &worktrees)
    } else {
        notes_opening(&record)
    };
    let transcript = task_round_transcript_path(&c.data_dir, &input.task, "agent", round);
    let transcript_id = format!("{}-agent-{round}", input.task);
    create_transcript(&transcript, &transcript_id, &cwd).await?;
    prepare_transcript_writer(&transcript, &transcript_id);
    let model_id = input.model.clone().filter(|m| !m.trim().is_empty()).unwrap_or_default();
    if model_id.is_empty() {
        bail!("the task role has no model");
    }
    let fake_url = fake_model_url();
    let recorded = recorded_model(session_model(input.declared_model.as_str(), model_id.as_str()), fake_url.is_some());
    c.store.upsert_task_transcript(
        &input.task,
        &input.project,
        &input.role,
        &recorded,
        &transcript.to_string_lossy(),
        &transcript.to_string_lossy(),
    )?;
    let run_dir = PathBuf::from(&input.run_dir);
    fs::create_dir_all(&run_dir)?;
    let state_dir = run_dir.join("state").join(format!("agent-{round}"));
    let control_dir = run_dir.join("state").join(format!("agent-{round}-control"));
    let mut roots: Vec<PathBuf> = plan.iter().map(|r| PathBuf::from(&r.target.worktree)).collect();
    if let Some(task_dir) = run_dir.parent() {
        let base = fs::canonicalize(task_dir).unwrap_or_else(|_| task_dir.to_path_buf());
        for id in &input.declared_repos {
            roots.push(base.join(format!("{}-{id}", input.task)));
        }
    }
    let writable = vec![transcript.clone()];
    let cache = input.build_cache.as_ref().and_then(crate::sandbox::CacheClient::of);
    let runtime = if input.permission == "read-only" {
        None
    } else {
        Some(prepare_sandbox_with_cache(&input.permission, &roots, &state_dir, &control_dir, &writable, cache.as_ref())?)
    };
    let jobs = Jobs::open(control_dir.join("jobs"), state_dir.join("jobs"), crate::jobs::JobSettings::for_round(input.agent_timeout), &transcript_id)?;
    let _sweep = jobs.sweep().guard();
    for root in &roots {
        jobs.sweep().dir(root.clone());
    }
    let survivors = jobs.stop_survivors("its watcher died with the control plane; stopped when the round ran again");
    if !survivors.is_empty() {
        eprintln!("[agent] stopped the job(s) an earlier run of {transcript_id} left running: {:?}", survivors.iter().map(|r| r.name()).collect::<Vec<_>>());
    }
    let bash_timeout = input.agent_timeout.map(|t| t.max(1) as f64);
    let gh_extra: Vec<(String, String)> = match input.github_auth.as_ref() {
        Some(gh) => {
            let token = crate::sandbox::read_github_token_file(Path::new(&gh.token_path))?;
            crate::sandbox::github_credential_env(&token, &gh.host)
        }
        None => Vec::new(),
    };
    let mut tools = crate::tools::permission_tools_with_extra(&input.permission, runtime.as_ref(), &cwd, bash_timeout, &jobs, &gh_extra)?;
    tools.extend(extra_tools(&jobs));
    tools.push(crate::guide::tool_with_checks(crate::guide::Guide::resolve(), input.checks_summary.clone()));
    tools.push(final_report_tool());

    let proxy = c.gateway.proxy().to_owned();
    let (proxy, bearer) = match &fake_url {
        Some(url) => (url.clone(), Bearer::Fixed("fake".to_owned())),
        None => (proxy, token),
    };
    tools.extend(crate::web::web_tools(crate::web::WebAccess::new(&proxy, bearer.clone(), false)));
    let settings = match &fake_url {
        Some(_) => crate::services::ModelSettings::default(),
        None => c.gateway.model_settings(&model_id, &bearer.presented().await).await,
    };
    let model = gateway_model(&model_id, &proxy, false, &settings);
    let http = crate::http::client_with_timeout(input.agent_timeout.map(|t| Duration::from_secs(t.max(60).saturating_add(60))))?;
    let provider = gateway_provider(model.clone(), &settings, bearer, http, None);
    let system_prompt = input.role_prompt.trim();
    let trim = crate::trim::TrimState::new(crate::history::estimate_tokens(system_prompt), settings.context_window, settings.max_output_tokens);
    let storage = JsonlSessionStorage::load(
        transcript_fs(&cwd),
        &transcript.to_string_lossy(),
        Arc::new(SystemClock),
        Arc::new(DefaultIdGenerator::new()),
    )
    .await
    .map_err(|e| anyhow::anyhow!("cannot open transcript {}: {e}", transcript.display()))?;
    let hs = HarnessSession::new(Arc::new(storage), None);
    trim.set_session(&hs);
    tools.push(trim.context_edit());
    let prior_history = load_prior_history(&c.data_dir, input, &record).await;
    let transform_context: rpi_agent::hooks::TransformContext = match &prior_history {
        Some(prior) => {
            let prior_messages = prior.messages.clone();
            let inner = trim.hook();
            Arc::new(move |messages: Vec<rpi_agent::AgentMessage>, signal: CancellationToken| {
                let prior_messages = prior_messages.clone();
                let inner = inner.clone();
                Box::pin(async move {
                    let mut out = prior_messages;
                    out.extend(messages);
                    inner(out, signal).await
                }) as std::pin::Pin<Box<dyn std::future::Future<Output = Vec<rpi_agent::AgentMessage>> + Send>>
            })
        }
        None => trim.hook(),
    };
    let (emitter, mut rx) = BroadcastEmitter::new(2048);
    let waits = Arc::new(Waits::new(Arc::new(emitter)));
    let harness = match AgentHarness::create(AgentHarnessOptions {
        model: model.clone(),
        thinking_level: thinking_level(&input.thinking),
        tools: tools.into_iter().map(HarnessTool::new).collect(),
        system_prompt: (!system_prompt.is_empty()).then(|| system_prompt.to_owned()),
        session: hs,
        models: vec![provider],
        allow_existing_session: true,
        agent_emitter: Some(waits.clone()),
        transform_context: Some(transform_context),
        ..Default::default()
    })
    .await
    {
        Ok(h) => h,
        Err(e) => {
            remove_transcript_lock(&transcript);
            bail!("harness: {e}");
        }
    };
    waits.set_harness(&harness);

    let mut prompt = prompt(input, &plan, &cwd, &handover);
    if let Some(prior) = &prior_history {
        eprintln!("[agent] task {} round {} resumes {} messages from its round {} transcript", input.task, input.round, prior.messages.len(), input.round - 1);
        prompt = format!("{}\n\n{prompt}", continuation_note(&prior.reason, input.round - 1));
    }
    let h = harness.clone();
    let mut run: Option<RunHandle> = Some(tokio::spawn(async move { h.prompt_text(&prompt, Vec::new()).await }));
    let mut changes = jobs.subscribe();
    let mut stop_reason: Option<String> = None;
    let mut joined = None;
    let mut turns = 0i64;
    let mut tokens = 0u64;
    let mut last_text = String::new();
    let mut report = None;
    let mut job_exits: crate::jobs::JobExits = BTreeMap::new();
    let wall_clock = input.agent_timeout.map(|t| t.max(1));
    let deadline = async move {
        match wall_clock {
            Some(t) => tokio::time::sleep(Duration::from_secs(t)).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(deadline);
    let stall_s = input.agent_stall_s.max(1);
    let stall = tokio::time::sleep(Duration::from_secs(stall_s));
    tokio::pin!(stall);
    let mut beat = tokio::time::interval(Duration::from_secs(10));
    beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    beat.tick().await;
    let mut stop_tick = tokio::time::interval(Duration::from_millis(500));
    stop_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut silent = |_: crate::turn::StreamEvent| {};
    loop {
        let mut progress = false;
        let mut run_ended = false;
        let mut job_changed = false;
        let mut over = false;
        tokio::select! {
            result = await_run(run.as_mut()), if run.is_some() => {
                joined = Some(result);
                run_ended = true;
            }
            _ = &mut deadline => {
                let t = input.agent_timeout.unwrap_or(1).max(1);
                stop_reason = Some(format!("agent round timed out after {t} s"));
                let _ = harness.stop_preserving_queue();
                if run.is_some() {
                    match tokio::time::timeout(Duration::from_secs(10), await_run(run.as_mut())).await {
                        Ok(result) => { joined = Some(result); run_ended = true; }
                        Err(_) => {}
                    }
                }
                over = true;
            }
            _ = &mut stall, if run.is_some() => {
                stop_reason = Some(crate::types::stall_reason(stall_s));
                let _ = harness.stop_preserving_queue();
                match tokio::time::timeout(Duration::from_secs(10), await_run(run.as_mut())).await {
                    Ok(result) => { joined = Some(result); run_ended = true; }
                    Err(_) => {}
                }
                over = true;
            }
            _ = stop_tick.tick() => {
                if stop_path.exists() {
                    let _ = fs::remove_file(&stop_path);
                    stop_reason = Some("stopped by a person".to_owned());
                    let _ = harness.stop_preserving_queue();
                    if run.is_some() {
                        match tokio::time::timeout(Duration::from_secs(10), await_run(run.as_mut())).await {
                            Ok(result) => { joined = Some(result); run_ended = true; }
                            Err(_) => {}
                        }
                    }
                    over = true;
                }
            }
            _ = beat.tick(), if heartbeat.is_some() => {
                if let Err(e) = heartbeat.unwrap().record_heartbeat("running", turns.max(1)).await {
                    stop_reason = Some(format!("activity cancelled or timed out while the agent ran (heartbeat rejected: {e})"));
                    let _ = harness.stop_preserving_queue();
                    if run.is_some() {
                        match tokio::time::timeout(Duration::from_secs(10), await_run(run.as_mut())).await {
                            Ok(result) => { joined = Some(result); run_ended = true; }
                            Err(_) => {}
                        }
                    }
                    over = true;
                }
            }
            _ = crate::jobs::Jobs::wait_change(&mut changes) => {
                job_changed = true;
            }
            ev = rx.recv() => match ev {
                Ok(event) => {
                    progress = fold_event(&event, &mut report, &mut turns, &mut tokens, &mut last_text);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
        if run_ended {
            run = None;
            waits.flush().await;
        } else if over {
            if let Some(h) = run.take() {
                h.abort();
                joined = Some(h.await);
            }
        }
        if over {
            break;
        }
        if run_ended {
            while let Ok(event) = rx.try_recv() {
                progress |= fold_event(&event, &mut report, &mut turns, &mut tokens, &mut last_text);
            }
            if report.is_some() {
                break;
            }
            match settle_after_run(&harness, &jobs, &mut job_exits, &mut silent).await {
                After::Run => {
                    run = Some(continue_run(&harness));
                    stall.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(stall_s));
                }
                After::Wait => {}
                After::Ended => break,
            }
        } else if job_changed {
            if run.is_some() {
                deliver_exits(&harness, &jobs, &mut job_exits, &mut silent).await;
                progress = true;
            } else {
                match settle_after_run(&harness, &jobs, &mut job_exits, &mut silent).await {
                    After::Run => {
                        run = Some(continue_run(&harness));
                        stall.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(stall_s));
                    }
                    After::Wait => {}
                    After::Ended => break,
                }
            }
        }
        if progress {
            if let Some(h) = heartbeat {
                let _ = h.record_heartbeat("running", turns.max(1)).await;
            }
            stall.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(stall_s));
        }
    }
    if joined.is_none() {
        if let Some(h) = run.take() {
            joined = Some(h.await);
        }
    }
    let result = joined;
    waits.flush().await;
    let figures = waits.figures();
    if let Some(line) = crate::types::cost_notice("round", tokens, turns, input.agent_token_budget, input.agent_turn_budget) {
        if let Err(e) = crate::transcript::append_round_notice(&harness, &line).await {
            eprintln!("[agent] round {round} of task {}: the cost notice could not be written: {e:#}", input.task);
        }
    }
    close_jobs(&harness, &jobs, job_exits, "the round ended", &mut silent).await;
    let processes_stopped = jobs.sweep().stopped();
    release(&harness, &transcript).await;

    let (mut status, mut report) = if let Some(reason) = stop_reason {
        ("failed".to_owned(), json!({"error": reason, "summary": reason, "wait_reason": reason, "cause": round_cause(&reason)}))
    } else {
        match result {
            Some(Ok(Ok(result))) => match result.outcome {
                HarnessRunOutcome::Completed { .. } => match report.as_ref().and_then(normalize_report) {
                    Some(r) => {
                        let status = report.as_ref().and_then(|p| p.get("status")).and_then(Value::as_str).unwrap_or("failed").to_owned();
                        (status, r)
                    }
                    None => (
                        "failed".to_owned(),
                        empty_report(if last_text.is_empty() {
                            "The agent ended without a valid final_report.".to_owned()
                        } else {
                            format!("The agent ended without a valid final_report. Last assistant text: {}", last_text.chars().take(300).collect::<String>())
                        })
                        .with_cause(RoundCause::Agent),
                    ),
                },
                HarnessRunOutcome::Aborted { .. } => ("failed".to_owned(), empty_report("The agent run was aborted.").with_cause(RoundCause::Agent)),
                HarnessRunOutcome::Failed { error, .. } => ("failed".to_owned(), run_failure_report(&error.code, &error.message)),
                HarnessRunOutcome::Suspended { .. } => ("failed".to_owned(), json!({"error": "agent: the run suspended", "cause": RoundCause::Agent})),
            },
            Some(Ok(Err(e))) => ("failed".to_owned(), json!({"error": format!("agent: {e}"), "cause": RoundCause::Agent})),
            Some(Err(e)) => ("failed".to_owned(), json!({"error": format!("agent: {e}"), "cause": RoundCause::Agent})),
            None => ("failed".to_owned(), json!({"error": "agent: the run did not finish", "cause": RoundCause::Agent})),
        }
    };

    let mut commit = None;
    if status == "done" {
        let plan = plan_with_opened(&plan, input);
        let mut moved = None;
        for r in &plan {
            let wt = Path::new(&r.target.worktree);
            let head = git(wt, &["rev-parse", "HEAD"])?;
            if head != r.base {
                moved = Some((r.target.id.clone(), r.base.clone(), head));
                break;
            }
        }
        if let Some((repo, from, to)) = moved {
            status = "failed".into();
            let agent_summary = report.get("summary").and_then(Value::as_str).unwrap_or("");
            report = json!({
                "summary": format!("The agent moved HEAD itself in {repo} (forbidden); the control plane made no commit. Agent summary: {agent_summary}"),
                "files_changed": [],
                "tests_run": report.get("tests_run").cloned().unwrap_or_else(|| json!([])),
                "open_questions": [format!("HEAD moved from {from} to {to} by the agent in {repo}")],
            });
        } else if input.rebase_resolution {
            let agent_summary = report.get("summary").and_then(Value::as_str).unwrap_or("").to_owned();
            match resolution_tree(&plan, &conflicted)? {
                ResolutionTree::Ready { files, staged } => {
                    report["files_changed"] = json!(files);
                    report["staged"] = json!(staged);
                }
                ResolutionTree::NotReady(why) => {
                    status = "failed".into();
                    report["summary"] = json!(format!("The round's tree is not ready: {why}. Agent summary: {agent_summary}"));
                    report["files_changed"] = json!([]);
                    report["no_change"] = json!("not_ready");
                }
            }
        } else {
            let changed: Vec<(PlanRepo, Vec<String>)> = plan
                .iter()
                .map(|r| changed_files(Path::new(&r.target.worktree)).map(|f| (r.clone(), f)))
                .collect::<anyhow::Result<_>>()?;
            let nonempty: Vec<&(PlanRepo, Vec<String>)> = changed.iter().filter(|(_, files)| !files.is_empty()).collect();
            let later = input.round > 1 || input.rework;
            let agent_summary = report.get("summary").and_then(Value::as_str).unwrap_or("").to_owned();
            if later && nonempty.is_empty() {
                if let Some(why) = tree_blocker(&plan, input, true)? {
                    status = "failed".into();
                    report["summary"] = json!(format!("The round changed nothing and the tree is not ready: {why}. Agent summary: {agent_summary}"));
                    report["files_changed"] = json!([]);
                    report["no_change"] = json!("not_ready");
                } else {
                    status = "done".into();
                    report["summary"] = json!(format!("The round changed nothing: the tree already held the resolution; nothing to change. Agent summary: {agent_summary}"));
                    report["files_changed"] = json!([]);
                    report["no_change"] = json!("ready");
                }
            } else if nonempty.is_empty() {
                status = "done".into();
                report["summary"] = json!(format!("Agent reported done but changed nothing. Agent summary: {agent_summary}"));
                report["files_changed"] = json!([]);
            } else if later {
                if let Some(why) = tree_blocker(&plan, input, false)? {
                    status = "failed".into();
                    report["summary"] = json!(format!("The round's tree is not ready: {why}. Agent summary: {agent_summary}"));
                    report["files_changed"] = json!([]);
                    report["no_change"] = json!("not_ready");
                } else {
                    let files: Vec<String> = if nonempty.len() <= 1 {
                        nonempty.iter().flat_map(|(_, f)| f.clone()).collect()
                    } else {
                        nonempty.iter().flat_map(|(r, files)| files.iter().map(move |f| format!("{}:{}", r.target.id, f))).collect()
                    };
                    report["files_changed"] = json!(files);
                    let message = commit_message(&input.task, &report);
                    for (r, _) in &nonempty {
                        let sha = commit_all(Path::new(&r.target.worktree), &message)?;
                        if commit.is_none() {
                            commit = Some(sha);
                        }
                    }
                    status = "done".into();
                }
            } else {
                let files: Vec<String> = if nonempty.len() <= 1 {
                    nonempty.iter().flat_map(|(_, f)| f.clone()).collect()
                } else {
                    nonempty.iter().flat_map(|(r, files)| files.iter().map(move |f| format!("{}:{}", r.target.id, f))).collect()
                };
                report["files_changed"] = json!(files);
                let message = commit_message(&input.task, &report);
                for (r, _) in &nonempty {
                    let sha = commit_all(Path::new(&r.target.worktree), &message)?;
                    if commit.is_none() {
                        commit = Some(sha);
                    }
                }
                status = "done".into();
            }
        }
    }
    if status != "done" && report.get("cause").is_none() {
        report["cause"] = json!(RoundCause::Agent);
    }
    report["processes_stopped"] = processes_stopped;
    report["trims"] = trim.report();

    Ok(RoundOut {
        status,
        commit,
        report,
        session: transcript.to_string_lossy().into_owned(),
        turns,
        transcript,
        waits: figures,
    })
}

#[cfg(test)]
mod handover_tests {
    use super::*;

    fn record() -> Value {
        json!({
            "rounds": [
                {"round": 1, "status": "done", "rework": false, "commit": "c1", "reason": null, "report": {"summary": "Round one", "files_changed": ["a.rs"], "verified": ["./verify.sh: green"], "not_verified": [], "open_questions": [], "tests_run": ["./verify.sh: green"]}},
                {"round": 2, "status": "done", "rework": true, "commit": "c2", "reason": null, "report": {"summary": "Round two.\n\nSecond line of it.", "files_changed": ["a.rs", "b.rs"], "verified": ["cargo test: 3 passed"], "not_verified": ["ui-events: needs the host"], "open_questions": ["Which way?"], "finding_answers": [{"title": "A thing", "disposition": "fixed", "reason": "moved it"}]}},
                {"round": 3, "status": null, "commit": null, "reason": null, "report": null},
            ],
            "checks": [
                {"item": "control-tests", "repo": "app", "verdict": "green", "reason": null, "findings": [], "reds": []},
                {"item": "no-comments", "repo": "app", "verdict": "red", "reason": "verification no-comments: red (1 finding(s))", "findings": [{"file": "src/a.rs", "line": 3, "rule": "comment.rs", "excerpt": "a comment line"}], "reds": []},
                {"item": "gateway-tests", "repo": null, "verdict": "error", "reason": null, "findings": [], "reds": [], "error": "workspace is not clean"},
            ],
            "reviews": [
                {"round": 1, "status": "done", "findings": [
                    {"round": 1, "title": "A thing", "blocking": true, "file": "src/a.rs", "line": 12, "detail": "the detail", "disposition": "fixed", "answer": "moved it", "status": "resolved", "resolved_round": 2, "rounds": [1], "answer_round": 2},
                    {"round": 1, "title": "A remark", "blocking": false, "file": "", "line": 0, "detail": "", "disposition": null, "answer": null, "status": "resolved", "resolved_round": 2, "rounds": [1], "answer_round": null},
                ], "notes": []},
                {"round": 2, "status": "done", "findings": [
                    {"round": 2, "title": "Another thing", "blocking": true, "file": "src/b.rs", "line": 3, "detail": "d\n\nmore of it", "reproduction": "Read src/b.rs at line 3", "disposition": null, "answer": null, "status": "open", "resolved_round": null, "rounds": [2], "answer_round": null},
                    {"round": 2, "title": "Back again", "blocking": true, "file": "src/c.rs", "line": 1, "detail": "d", "disposition": "fixed", "answer": "tried", "status": "re-reported", "resolved_round": null, "rounds": [1, 2], "answer_round": 2},
                ], "notes": []},
            ],
        })
    }

    #[test]
    fn the_report_is_shown_verbatim_with_every_structured_field() {
        assert_eq!(
            report_verbatim(&record()["rounds"][1]["report"]),
            "summary:\nRound two.\n\nSecond line of it.\n\nfiles_changed:\n- a.rs\n- b.rs\n\nverified:\n- cargo test: 3 passed\n\nnot_verified:\n- ui-events: needs the host\n\nopen_questions:\n- Which way?\n\nfinding_answers:\n- A thing — fixed — moved it"
        );
        assert_eq!(
            report_verbatim(&json!({"summary": "  ", "verified": [], "extra": {"a": 1}})),
            "summary:\nnone\n\nfiles_changed:\n- none\n\nverified:\n- none\n\nnot_verified:\n- none\n\nopen_questions:\n- none\n\nfinding_answers:\n- none\n\nextra: {\"a\":1}"
        );
        let with_both = report_verbatim(&record()["rounds"][0]["report"]);
        assert!(with_both.ends_with("\n\nfinding_answers:\n- none\n\ntests_run: the same lines as verified"), "tests_run is named where it repeats verified, and its lines are not printed twice:\n{with_both}");
        assert_eq!(with_both.matches("./verify.sh: green").count(), 1, "{with_both}");
        let legacy = json!({"summary": "Old", "verified": [], "tests_run": ["./verify.sh: green"]});
        assert_eq!(
            report_verbatim(&legacy),
            "summary:\nOld\n\nfiles_changed:\n- none\n\nverified:\n- none\n\nnot_verified:\n- none\n\nopen_questions:\n- none\n\nfinding_answers:\n- none\n\ntests_run:\n- ./verify.sh: green"
        );
        assert_eq!(report_verbatim(&json!({"summary": "None", "verified": ["a"], "tests_run": []})).ends_with("\n\ntests_run:\n- none"), true);
    }

    #[test]
    fn a_switched_round_keeps_the_model_the_task_declared_on_its_session_row() {
        assert_eq!(session_model("glm-5.4", "deepseek-v4-flash"), "glm-5.4", "the chain moved, the declaration did not");
        assert_eq!(session_model("", "glm-5.4"), "glm-5.4", "an input from before the field existed keeps the round's own model");
        assert_eq!(session_model("  glm-5.4  ", "deepseek-v4-flash"), "glm-5.4");
    }

    #[test]
    fn the_previous_round_is_the_last_one_before_this_round() {
        let record = record();
        assert_eq!(previous_round(&record, 3).unwrap()["round"], 2);
        assert_eq!(previous_round(&record, 2).unwrap()["round"], 1);
        assert!(previous_round(&record, 1).is_none(), "a first round has no previous one");
        assert!(previous_round(&json!({}), 2).is_none());
    }

    #[test]
    fn notes_are_added_work_in_the_order_they_were_written() {
        let record = json!({"notes": [
            {"id": 1, "actor": "host", "at": "2026-12-08T10:00:00Z", "text": "First."},
            {"id": 2, "actor": "nightwatch", "at": "2026-12-08T10:05:00Z", "text": "Second."},
        ]});
        assert_eq!(notes_opening(&record), format!("{NOTES_LEAD}\n- host at 2026-12-08T10:00:00Z: First.\n- nightwatch at 2026-12-08T10:05:00Z: Second.\n\n"));
        assert_eq!(notes_opening(&json!({"notes": []})), "");
        assert_eq!(notes_opening(&json!({})), "");
        assert_eq!(handover_opening(&record, "t", 1, &[]), notes_opening(&record), "a first round with a note carries it before the ticket");
    }

    #[test]
    fn checks_and_findings_are_rendered_from_the_record_alone() {
        let record = record();
        assert_eq!(
            checks_facts(&record),
            "Checks run, oldest first:\n- control-tests (repository app): green\n- no-comments (repository app): red — verification no-comments: red (1 finding(s))\n    - src/a.rs:3 comment.rs (a comment line)\n- gateway-tests: error"
        );
        assert_eq!(
            findings_facts(&record),
            "Findings, by review round (one title is one finding):\n- review round 1 (done): [blocking] A thing — src/a.rs:12 — status: resolved (review round 2 did not report it again) — answered in agent round 2: fixed — moved it\n    detail: the detail\n- review round 1 (done): [non-blocking] A remark — - — status: resolved (review round 2 did not report it again) — unanswered\n- review round 2 (done): [blocking] Another thing — src/b.rs:3 — status: open — unanswered\n    detail: d\n    reproduction: Read src/b.rs at line 3\n- review round 2 (done): [blocking] Back again — src/c.rs:1 — status: re-reported (reported again after a rework; review rounds 1, 2) — answered in agent round 2: fixed — tried\n    detail: d"
        );
        assert_eq!(checks_facts(&json!({})), "Checks run, oldest first:\n- none: no verification has run yet");
        assert_eq!(findings_facts(&json!({})), "Findings, by review round (one title is one finding):\n- none: no review round has run");
        assert_eq!(findings_facts(&json!({"reviews": [{"round": 2, "status": "failed", "findings": []}]})), "Findings, by review round (one title is one finding):\n- review round 2 (failed): no findings");
    }

    #[test]
    fn a_round_without_a_report_says_why_from_its_row_and_never_nothing() {
        let why = |previous: &Value| no_report_reason(previous);
        assert_eq!(why(&json!({"status": "failed", "reason": "agent: sse error: interrupted\nmore of it"})), "agent: sse error: interrupted");
        assert_eq!(why(&json!({"status": "failed", "reason": "  ", "report": {"error": "agent: panicked"}})), "agent: panicked");
        assert_eq!(why(&json!({"status": "failed", "report": {"wait_reason": "stalled for 300 s: no model call or tool result"}})), "stalled for 300 s: no model call or tool result");
        assert_eq!(why(&json!({"status": "failed", "report": {"summary": "The agent ended without a valid final_report."}})), "The agent ended without a valid final_report.");
        assert_eq!(why(&json!({"status": "error"})), "its row records status error and no reason");
        assert_eq!(why(&json!({})), "its row records status none and no reason");
    }

    #[test]
    fn numstat_and_new_files_are_counted_per_file() {
        assert_eq!(numstat_files("12\t3\tsrc/a.rs\n0\t0\tsrc/blob.bin\n-\t-\tsrc/other.bin\n"), vec![("src/a.rs".to_owned(), "+12 -3".to_owned()), ("src/blob.bin".to_owned(), "+0 -0".to_owned()), ("src/other.bin".to_owned(), "binary".to_owned())]);
        assert_eq!(file_lines(&[]), "\n  none");
        let many: Vec<(String, String)> = (0..COUNTED_FILES_LIMIT + 2).map(|i| (format!("f{i}"), "+1 -0".to_owned())).collect();
        let listed = file_lines(&many);
        let lines: Vec<&str> = listed.lines().collect();
        assert_eq!(lines.len(), COUNTED_FILES_LIMIT + 4, "every file is named:\n{listed}");
        let last_counted = format!("  f{} +1 -0", COUNTED_FILES_LIMIT - 1);
        assert_eq!((lines[1], lines[COUNTED_FILES_LIMIT]), ("  f0 +1 -0", last_counted.as_str()), "{listed}");
        assert_eq!(lines[COUNTED_FILES_LIMIT + 1], "  … and 2 more, without counts:", "{listed}");
        assert_eq!(lines[COUNTED_FILES_LIMIT + 2..].join("|"), "  f1000|  f1001", "the rest are named, without counts:\n{listed}");
        assert_eq!(file_lines(&many[..COUNTED_FILES_LIMIT]).lines().count(), COUNTED_FILES_LIMIT + 1, "no tail under the limit");
    }

    #[test]
    fn a_repository_without_a_commit_of_the_round_says_which_case_it_is() {
        let line = |previous: &Value| no_commit_line(previous, previous.get("commit").and_then(Value::as_str).filter(|c| !c.is_empty()));
        assert_eq!(line(&json!({"status": "failed", "commit": null})), "\n  no commit on its row (the control plane commits only a round that ended done; this round's status is failed)");
        assert_eq!(line(&json!({"status": null, "commit": null})), "\n  no commit on its row (the control plane commits only a round that ended done; its row has no status yet)");
        assert_eq!(line(&json!({"status": "done", "commit": null})), "\n  no commit on its row: the round ended done, and the control plane commits a done round's changes itself, so it changed nothing");
        assert_eq!(line(&json!({"status": "done", "commit": "c1", "report": {"summary": "Round one"}})), "\n  no commit of this round in this repository: the row's one commit c1 is not in it, and no commit in its history carries the round's message");
        assert_eq!(line(&json!({"status": "done", "commit": "c1"})), "\n  no commit of this round in this repository: the row's one commit c1 is not in it", "no report, so no message to search for");
        assert_eq!(line(&json!({"status": "failed", "commit": "c1"})), "\n  no commit of this round in this repository: the row's one commit c1 is not in it");
        assert_eq!(
            line(&json!({"status": "done", "commit": null, "report": {"staged": ["f", "g"]}})),
            "\n  no commit on its row: the round resolved a rebase that was under way, and such a round commits nothing: the rebase's own commit carries the resolution (the control plane staged what the round left unstaged: f, g)",
            "a resolution round's row says why it has no commit and what was staged for it"
        );
        assert_eq!(
            line(&json!({"status": "done", "commit": null, "report": {"staged": []}})),
            "\n  no commit on its row: the round resolved a rebase that was under way, and such a round commits nothing: the rebase's own commit carries the resolution (the round staged each resolved path itself)"
        );
        assert_eq!(counted(1, "commit"), "1 commit");
        assert_eq!(counted(2, "commit"), "2 commits");
    }

    #[test]
    fn a_commit_message_is_compared_as_git_stored_it() {
        let report = json!({"summary": "Round one\n\nWhat is next: the test.\n", "verified": ["cargo test: 2 passed"], "not_verified": []});
        let stored = commit_message("t", &report);
        assert_eq!(git_cleanup_default(&stored), "ticket t: Round one\n\nRound one\n\nWhat is next: the test.\nverified: cargo test: 2 passed");
        let written = format!("# a note the agent left\n\n\n{}\n\n\n", stored.replace("the test.", "the test.   "));
        assert_eq!(git_cleanup_default(&written), git_cleanup_default(&stored), "commentary, trailing whitespace and doubled empty lines are not part of the message");
        let other = commit_message("t", &json!({"summary": "Round one\n\nWhat is next: the test.\n", "verified": ["cargo test: 1 passed"], "not_verified": []}));
        assert_ne!(git_cleanup_default(&other), git_cleanup_default(&stored), "another round's report is another message, whatever its subject");
        assert_eq!(git_cleanup_default("# only commentary\n\n\n"), "");
    }
}

#[cfg(test)]
mod resume_history_tests {
    use super::*;
    use rpi_ai::types::{UserContent, UserMessage, UserRole};

    fn user_message(text: &str, timestamp: i64) -> rpi_agent::AgentMessage {
        rpi_agent::AgentMessage::User(UserMessage { role: UserRole, content: UserContent::Text(text.to_owned()), timestamp })
    }

    #[test]
    fn only_non_rework_continuations_after_round_one_resume_history() {
        let mut input: AgentIn = serde_json::from_value(json!({
            "task": "261228-AbCd",
            "project": "sandbar",
            "repo": {"id": "sandbar", "branch": "b", "mode": "worktree", "base_commit": "abc", "worktree": "/wt"},
            "spec": "spec",
            "run_dir": "/run",
            "role": "developer",
            "round": 2,
            "resume": true
        })).unwrap();
        assert!(should_resume_history(&input));
        input.rework = true;
        assert!(!should_resume_history(&input));
        input.rework = false;
        input.rebase_resolution = true;
        assert!(!should_resume_history(&input));
        input.rebase_resolution = false;
        input.resume = false;
        assert!(!should_resume_history(&input));
        input.resume = true;
        input.round = 1;
        assert!(!should_resume_history(&input));
    }

    #[test]
    fn continuation_note_names_reason_kept_worktree_and_git_diff() {
        let note = continuation_note("heartbeat rejected: activity cancelled or timed out", 4);
        assert!(note.contains("heartbeat rejected: activity cancelled or timed out"));
        assert!(note.contains("uncommitted changes were kept as they were"));
        assert!(note.contains("git status and git diff"));
        assert!(note.contains("agent round 4"));
    }

    #[tokio::test]
    async fn prior_messages_load_unchanged_in_order_and_missing_or_corrupt_fall_back() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_path_buf();
        let path = cwd.join("agent-1.jsonl");
        let missing = cwd.join("missing.jsonl");
        assert!(prior_messages_from(&missing).await.is_err());

        create_transcript(&path, "resume-test", &cwd).await.unwrap();
        assert!(prior_messages_from(&path).await.is_err(), "a header-only transcript has no user turn");

        let storage = JsonlSessionStorage::load(
            transcript_fs(&cwd),
            &path.to_string_lossy(),
            Arc::new(SystemClock),
            Arc::new(DefaultIdGenerator::new()),
        ).await.unwrap();
        let hs = HarnessSession::new(Arc::new(storage), None);
        let first = user_message("first brief", 1_700_000_000_000);
        let second = user_message("steer from person", 1_700_000_001_000);
        hs.append_message(first.clone()).await.unwrap();
        hs.append_message(second.clone()).await.unwrap();
        drop(hs);
        remove_transcript_lock(&path);

        let loaded = prior_messages_from(&path).await.unwrap();
        assert_eq!(loaded, vec![first, second]);
        let last = continuation_note("503 from gateway", 1) + "\n\nnext brief";
        let mut context = loaded.clone();
        context.push(user_message(&last, 1_700_000_002_000));
        assert_eq!(context[..2], loaded[..]);
        assert!(matches!(&context[2], rpi_agent::AgentMessage::User(u) if u.content.as_text() == Some(last.as_str())));

        std::fs::write(&path, "not a transcript\n").unwrap();
        assert!(prior_messages_from(&path).await.is_err(), "a corrupt transcript is an error for the caller to fall back on");
    }
}
