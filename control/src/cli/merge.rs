//! `sandbar merge new | list | show`: merge tickets for a bot branch (261204-xLfa).
#![allow(unreachable_pub)]
use anyhow::bail;
use serde_json::{Value, json};

use crate::cli::args::Args;
use crate::cli::client::{Api, arr, cut, s};
use crate::cli::client::list as items;

fn urlencode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn owner_line(v: &Value) -> String {
    if let Some(line) = v.get("owner_line").and_then(Value::as_str).filter(|l| !l.trim().is_empty()) {
        return line.to_owned();
    }
    crate::api::merge_owner_line(v.get("owner").and_then(Value::as_str))
}

pub async fn new(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["project", "owner", "title", "jira", "as"], &["project", "owner"])?;
    let mut body = json!({"project": a.value("project").unwrap(), "owner": a.value("owner").unwrap()});
    if let Some(t) = a.value("title") {
        body["title"] = json!(t);
    }
    if let Some(j) = a.value("jira") {
        body["jira"] = json!(j);
    }
    let v = api.post_as("/v1/merges", body, a.value("as")).await?;
    println!("merge {}  project {}  branch {} -> {}  state {}", s(&v, "id"), s(&v, "project"), s(&v, "branch"), s(&v, "target"), s(&v, "state"));
    for line in candidate_lines(&v) {
        println!("{line}");
    }
    Ok(())
}

pub async fn list(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["project"], &[])?;
    let q = a.value("project").map(|p| format!("?project={}", urlencode(p))).unwrap_or_default();
    let v = api.get(&format!("/v1/merges{q}")).await?;
    for line in list_lines(&v) {
        println!("{line}");
    }
    Ok(())
}

pub fn list_lines(v: &Value) -> Vec<String> {
    let tickets = items(v, "");
    let mut out = vec![format!("{:<12} {:<10} {:<18} {:<10} {:<10} {:<8} {}", "id", "project", "branch", "target", "state", "commits", "title")];
    for m in tickets {
        out.push(format!("{:<12} {:<10} {:<18} {:<10} {:<10} {:<8} {}", s(m, "id"), s(m, "project"), s(m, "branch"), s(m, "target"), s(m, "state"), arr(m, "commit_lines").len(), s(m, "title")));
        out.extend(standing_lines(m).iter().map(|l| format!("  {l}")));
    }
    out.push(format!("{} merge ticket(s)", tickets.len()));
    out
}

pub fn standing_lines(v: &Value) -> Vec<String> {
    let mut out = distance_lines(v);
    out.extend(candidate_lines(v));
    out.extend(fix_task_lines(v));
    out.extend(red_lines(v));
    out
}

pub async fn show(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let Some(id) = a.pos(0) else { bail!("usage: sandbar merge show <id>") };
    let v = api.get(&format!("/v1/merges/{id}")).await?;
    println!("merge {}  project {}  branch {} -> {}  state {}", s(&v, "id"), s(&v, "project"), s(&v, "branch"), s(&v, "target"), s(&v, "state"));
    println!("  title {}  {}", s(&v, "title"), owner_line(&v));
    for line in distance_lines(&v) {
        println!("{line}");
    }
    for line in candidate_lines(&v) {
        println!("{line}");
    }
    let commits = arr(&v, "commit_lines");
    if commits.is_empty() {
        println!("  commits none");
    } else {
        for c in commits {
            println!("  commit {}", c.as_str().unwrap_or(""));
        }
    }
    for line in fix_task_lines(&v) {
        println!("{line}");
    }
    for line in red_lines(&v) {
        println!("{line}");
    }
    if let Some(by) = v.pointer("/approval/actor").and_then(Value::as_str).filter(|b| !b.is_empty()) {
        let dec = v.pointer("/approval/decision").and_then(Value::as_str).unwrap_or("");
        if !dec.is_empty() {
            println!("  {dec} by {by}");
        }
    }
    for line in landing_red_lines(&v) {
        println!("{line}");
    }
    Ok(())
}

pub fn distance_lines(v: &Value) -> Vec<String> {
    arr(v, "distance")
        .iter()
        .map(|d| {
            let (ahead, behind) = (d.get("ahead").and_then(Value::as_u64).unwrap_or(0), d.get("behind").and_then(Value::as_u64).unwrap_or(0));
            let plural = |n: u64, word: &str| if n == 1 { format!("{n} {word}") } else { format!("{n} {word}s") };
            let standing = match (ahead, behind) {
                (0, 0) => "is level with".to_owned(),
                (_, 0) => format!("is {} of", plural(ahead, "commit")),
                (0, _) => format!("is {} behind", plural(behind, "landing")),
                _ => format!("is {}, {} behind", plural(ahead, "commit"), plural(behind, "landing")),
            };
            format!("  distance  {}: {} {} {}", s(d, "repo"), s(d, "source"), standing, s(d, "target"))
        })
        .collect()
}

pub fn candidate_lines(v: &Value) -> Vec<String> {
    arr(v, "candidate").iter().map(candidate_line).collect()
}

pub fn candidate_line(c: &Value) -> String {
    let commit = match c.get("commit").and_then(Value::as_str).filter(|x| !x.trim().is_empty()) {
        Some(commit) => cut(commit, 12),
        None => "no commit recorded".to_owned(),
    };
    format!("  candidate  {}: {} {} -> {}", s(c, "repo"), commit, s(c, "source"), s(c, "target"))
}

pub fn fix_task_lines(v: &Value) -> Vec<String> {
    arr(v, "fix_tasks")
        .iter()
        .map(|f| {
            let mut line = format!("  fix task  {}  {}  {}", s(f, "task"), s(f, "state"), s(f, "title"));
            let owner = f.get("owner").and_then(Value::as_str).filter(|o| !o.is_empty());
            match owner {
                Some(o) => line.push_str(&format!("  (owner {o})")),
                None => line.push_str("  (handed back to a person)"),
            }
            if let Some(r) = f.get("reason").and_then(Value::as_str).filter(|r| !r.trim().is_empty()) {
                line.push_str(&format!(": {}", cut(r, 160)));
            }
            line
        })
        .collect()
}

pub fn red_lines(v: &Value) -> Vec<String> {
    arr(v, "reds").iter().filter_map(|r| r.as_str()).filter(|r| !r.trim().is_empty()).map(|r| format!("  red  {r}")).collect()
}

pub fn landing_red_lines(v: &Value) -> Vec<String> {
    arr(v, "landing_reds").iter().map(|r| {
        let reds: Vec<String> = arr(r, "reds").iter().map(|x| x.as_str().unwrap_or("").to_owned()).collect();
        format!("  landed red {}  {}  {}  {}", s(r, "task"), s(r, "repo"), cut(s(r, "commit"), 12), if reds.is_empty() { "-".to_owned() } else { reds.join("; ") })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_show_names_the_owner_with_the_approve_note() {
        let owned = json!({"title": "merge bot/Orca", "owner": "Orca", "owner_line": "owner Orca (approve: a person)"});
        assert_eq!(owner_line(&owned), "owner Orca (approve: a person)", "who keeps it, who approves it: read, not guessed");
        let taken = json!({"title": "merge bot/Orca", "owner": null, "owner_line": "owner a person (approve: a person)"});
        assert_eq!(owner_line(&taken), "owner a person (approve: a person)", "a ticket a person took");
        assert_eq!(owner_line(&json!({"title": "t", "owner": "Orca"})), "owner Orca (approve: a person)", "a view that does not carry the line yet is answered in the same words");
        assert_eq!(owner_line(&json!({"title": "t", "owner": " Orca "})), "owner Orca (approve: a person)", "the name is trimmed");
        for bare in [json!({"title": "t", "owner": null}), json!({"title": "t"}), json!({"title": "t", "owner": ""}), json!({"title": "t", "owner_line": "  "})] {
            assert_eq!(owner_line(&bare), "owner a person (approve: a person)", "kept by a person: {bare}");
        }
        assert_eq!(owner_line(&json!({"owner_line": " owner Orca (approve: a person) "})), " owner Orca (approve: a person) ", "the view's line is printed as it is");
        assert_eq!(owner_line(&json!({"owner": "Orca"})), crate::api::merge_owner_line(Some("Orca")), "one function states the split: the view's own line");
    }

    #[test]
    fn merge_show_and_list_name_the_candidate_a_person_s_approval_lands() {
        let v = json!({"candidate": [
            {"repo": "sandbar", "source": "bot/Orca", "target": "main", "commit": "0123456789abcdef0123"},
            {"repo": "knowledge", "source": "bot/Orca", "target": "main", "commit": null},
        ]});
        assert_eq!(
            candidate_lines(&v),
            vec!["  candidate  sandbar: 0123456789a… bot/Orca -> main", "  candidate  knowledge: no commit recorded bot/Orca -> main"],
            "the commit the ticket verified and the approval fast-forwards to, cut like a landed red's"
        );
        assert!(candidate_lines(&json!({"id": "261207-0uHd"})).is_empty(), "a ticket that names no candidate prints nothing");
        let under = standing_lines(&json!({"candidate": v["candidate"], "distance": [{"repo": "sandbar", "source": "bot/Orca", "target": "main", "ahead": 4, "behind": 0}], "fix_tasks": [], "reds": ["no-comments: 93 finding(s)"]}));
        assert_eq!(under.len(), 4, "{under:#?}");
        assert_eq!(&under[1..3], &candidate_lines(&v)[..], "under a `merge list` row the same lines, after the distance and before the fix tasks");
    }

    #[test]
    fn merge_show_names_each_red_landing_the_ticket_would_bring() {
        let v = json!({"landing_reds": [
            {"task": "261206-redL", "repo": "app", "commit": "0123456789abcdef0123", "reds": ["control-tests: test_a, test_b"]},
            {"task": "261206-nnnR", "repo": "app", "commit": "fedcba9876543210fedc", "reds": []},
        ]});
        assert_eq!(landing_red_lines(&v), vec!["  landed red 261206-redL  app  0123456789a…  control-tests: test_a, test_b", "  landed red 261206-nnnR  app  fedcba98765…  -"]);
        assert!(landing_red_lines(&json!({"landing_reds": []})).is_empty());
        assert!(landing_red_lines(&json!({})).is_empty(), "a ticket that brings no red landing prints nothing");
    }

    #[test]
    fn merge_show_prints_the_distance_the_fix_tasks_and_the_reds() {
        let v = json!({
            "distance": [
                {"repo": "sandbar", "target": "main", "source": "bot/Orca", "ahead": 4, "behind": 6},
                {"repo": "knowledge", "target": "main", "source": "bot/Orca", "ahead": 1, "behind": 0},
                {"repo": "gateway", "target": "main", "source": "bot/Orca", "ahead": 0, "behind": 1},
                {"repo": "ui", "target": "main", "source": "bot/Orca", "ahead": 0, "behind": 0},
            ],
            "fix_tasks": [
                {"task": "261207-fix1", "title": "fix bot/Orca for merge 261207-0uHd: no-comments", "state": "running", "owner": "Orca", "reason": null},
                {"task": "261207-fix2", "title": "fix bot/Orca for merge 261207-0uHd: control-tests", "state": "awaiting_ruling", "owner": null, "reason": "handed back: a decision only a person can make"},
            ],
            "reds": ["no-comments: 93 finding(s)", "control-tests: cli::tests::a_red"],
        });
        assert_eq!(
            distance_lines(&v),
            vec![
                "  distance  sandbar: bot/Orca is 4 commits, 6 landings behind main",
                "  distance  knowledge: bot/Orca is 1 commit of main",
                "  distance  gateway: bot/Orca is 1 landing behind main",
                "  distance  ui: bot/Orca is level with main",
            ]
        );
        assert_eq!(
            fix_task_lines(&v),
            vec![
                "  fix task  261207-fix1  running  fix bot/Orca for merge 261207-0uHd: no-comments  (owner Orca)",
                "  fix task  261207-fix2  awaiting_ruling  fix bot/Orca for merge 261207-0uHd: control-tests  (handed back to a person): handed back: a decision only a person can make",
            ]
        );
        assert_eq!(red_lines(&v), vec!["  red  no-comments: 93 finding(s)", "  red  control-tests: cli::tests::a_red"]);
        let bare = json!({"id": "261207-0uHd"});
        assert!(distance_lines(&bare).is_empty() && fix_task_lines(&bare).is_empty() && red_lines(&bare).is_empty(), "a ticket with none of them prints nothing");
    }

    #[test]
    fn merge_list_prints_each_ticket_with_its_distance_its_fix_tasks_and_its_reds_under_its_row() {
        let v = json!([
            {
                "id": "261207-0uHd", "project": "sandbar", "branch": "bot/Orca", "target": "main", "state": "awaiting_ruling", "title": "merge bot/Orca: doctor/check",
                "commit_lines": ["a b", "c d", "e f", "g h"],
                "distance": [{"repo": "sandbar", "target": "main", "source": "bot/Orca", "ahead": 4, "behind": 17}],
                "fix_tasks": [{"task": "261207-fix1", "title": "fix bot/Orca for merge 261207-0uHd: no-comments", "state": "running", "owner": "Orca", "reason": null}],
                "reds": ["no-comments: 93 finding(s)"],
            },
            {"id": "261207-nexT", "project": "sandbar", "branch": "bot/nightwatch", "target": "main", "state": "verifying", "title": "merge bot/nightwatch", "commit_lines": []},
        ]);
        assert_eq!(
            list_lines(&v),
            vec![
                "id           project    branch             target     state      commits  title",
                "261207-0uHd  sandbar    bot/Orca           main       awaiting_ruling 4        merge bot/Orca: doctor/check",
                "    distance  sandbar: bot/Orca is 4 commits, 17 landings behind main",
                "    fix task  261207-fix1  running  fix bot/Orca for merge 261207-0uHd: no-comments  (owner Orca)",
                "    red  no-comments: 93 finding(s)",
                "261207-nexT  sandbar    bot/nightwatch     main       verifying  0        merge bot/nightwatch",
                "2 merge ticket(s)",
            ]
        );
        assert_eq!(standing_lines(&v[1]), Vec::<String>::new(), "a ticket with no distance, no fix task and no red adds no line under its row");
        assert_eq!(list_lines(&json!([])), vec!["id           project    branch             target     state      commits  title", "0 merge ticket(s)"], "no ticket: the heading and the count");
        assert_eq!(
            standing_lines(&json!({"distance": v[0]["distance"], "fix_tasks": v[0]["fix_tasks"], "reds": v[0]["reds"]})),
            vec![
                "  distance  sandbar: bot/Orca is 4 commits, 17 landings behind main",
                "  fix task  261207-fix1  running  fix bot/Orca for merge 261207-0uHd: no-comments  (owner Orca)",
                "  red  no-comments: 93 finding(s)",
            ],
            "under the row the same lines `merge show` prints, two spaces further in"
        );
    }
}
