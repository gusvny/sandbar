#![allow(unreachable_pub)]
use std::path::Path;

use crate::project::{ProjectFile, Verification};

pub const LEAD: &str = "The checks this task will face, generated when this round started from the project declaration and from each check's own description. A red check sends the task back for another round; the guide's `checks` topic answers this same text.";
pub const ENGINE_RULE_LABEL: &str = "What it rejects (the check's own rule):";
pub const PROJECT_RULE_LABEL: &str = "What it rejects (the project declares it):";
pub const PROJECT_NOTE_LABEL: &str = "This project's note:";
pub const NAME_ALONE: &str = "A check with no description is listed by name alone: it says nothing about what it rejects.";
pub const NONE: &str = "The checks this task will face: none declared.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFact {
    pub id: String,
    pub repositories: String,
    pub how: String,
    pub statement: Option<String>,
    pub statement_is_the_engine_rule: bool,
    pub note: Option<String>,
}

fn text(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned)
}

fn tool_of(item: &Verification) -> Option<&str> {
    item.tool.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

fn named(repo: &str, task_repos: &[String]) -> String {
    if task_repos.iter().any(|r| r == repo) {
        format!("repository {repo}")
    } else {
        format!("repository {repo} (this task has not opened it)")
    }
}

fn repositories_of(item: &Verification, project: &ProjectFile, task_repos: &[String]) -> String {
    match item.repo.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some("*") => "every repository this task changes".to_owned(),
        Some(repo) => named(repo, task_repos),
        None => match project.repositories.first() {
            Some(first) => named(&first.id, task_repos),
            None => "the first declared repository".to_owned(),
        },
    }
}

fn how_of(item: &Verification) -> String {
    match (tool_of(item), item.run.as_deref().map(str::trim).filter(|r| !r.is_empty())) {
        (Some(tool), _) => format!("built-in tool {tool}"),
        (None, Some(run)) => format!("command `{run}`"),
        (None, None) => "nothing declared".to_owned(),
    }
}

pub fn facts(project: &ProjectFile, task_repos: &[String]) -> Vec<CheckFact> {
    project
        .verifications
        .iter()
        .map(|item| {
            let engine_rule = tool_of(item).is_some();
            let statement = match tool_of(item) {
                Some(tool) => crate::builtin::describe(tool),
                None => text(&item.description),
            };
            let note = if engine_rule { text(&item.note) } else { None };
            CheckFact { id: item.id.clone(), repositories: repositories_of(item, project, task_repos), how: how_of(item), statement, statement_is_the_engine_rule: engine_rule, note }
        })
        .collect()
}

pub fn summary_of(facts: &[CheckFact]) -> String {
    if facts.is_empty() {
        return NONE.to_owned();
    }
    let mut out = String::from(LEAD);
    out.push_str("\n\n");
    for fact in facts {
        if fact.statement.is_none() {
            out.push_str(&format!("- {}\n", fact.id));
            continue;
        }
        out.push_str(&format!("- {} — applies to: {} — runs as: {}\n", fact.id, fact.repositories, fact.how));
        let label = if fact.statement_is_the_engine_rule { ENGINE_RULE_LABEL } else { PROJECT_RULE_LABEL };
        out.push_str(&format!("  {label} {}\n", fact.statement.as_deref().unwrap_or_default()));
        if let Some(note) = &fact.note {
            out.push_str(&format!("  {PROJECT_NOTE_LABEL} {note}\n"));
        }
    }
    if facts.iter().any(|f| f.statement.is_none()) {
        out.push_str(&format!("\n{NAME_ALONE}"));
    }
    out.trim_end().to_owned()
}

pub fn summary(project: &ProjectFile, task_repos: &[String]) -> String {
    summary_of(&facts(project, task_repos))
}

pub fn summary_at(workspace: Option<&Path>, task_repos: &[String]) -> String {
    let Some(workspace) = workspace else {
        return "The checks this task will face could not be generated when this round started: the task's project is not registered. Read the project declaration yourself before you write.".to_owned();
    };
    match crate::project::load_workspace(workspace) {
        Ok(loaded) => summary(&loaded.project, task_repos),
        Err(refusal) => format!("The checks this task will face could not be generated when this round started: the project declaration was refused ({refusal}). Read the declaration yourself before you write."),
    }
}

pub fn restates_the_rule(tool: &str, note: &str) -> Option<String> {
    let description = crate::builtin::describe(tool)?;
    let note = note.trim();
    crate::builtin::description_sentences(&description).into_iter().find(|sentence| note.contains(sentence.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DECLARATION: &str = r#"
version = 1
name = "demo"
[[repositories]]
id = "app"
branch = "main"
mode = "fast-forward"
[[repositories]]
id = "docs"
branch = "main"
mode = "fast-forward"
[[verifications]]
id = "control-tests"
repo = "app"
run = "./verify.sh"
description = "any test of the workspace that fails"
[[verifications]]
id = "no-comments"
tool = "builtin.no-comments"
repo = "*"
note = "the cleanup tickets remove the comments already in the tree"
[[verifications]]
id = "frontmatter"
tool = "builtin.frontmatter"
repo = "app"
[[verifications]]
id = "docs-tests"
repo = "docs"
run = "./docs.sh"
description = "a broken link in the docs"
[[verifications]]
id = "legacy"
repo = "app"
run = "./legacy.sh"
"#;

    fn project() -> ProjectFile {
        crate::project::parse_project(DECLARATION).expect("the declaration parses")
    }

    fn task() -> Vec<String> {
        vec!["app".to_owned()]
    }

    #[test]
    fn the_summary_names_every_check_and_says_what_each_rejects() {
        let text = summary(&project(), &task());
        assert!(text.starts_with(LEAD), "{text}");
        assert!(text.contains("- control-tests — applies to: repository app — runs as: command `./verify.sh`"), "{text}");
        assert!(text.contains("  What it rejects (the project declares it): any test of the workspace that fails"), "{text}");
        assert!(text.contains("- no-comments — applies to: every repository this task changes — runs as: built-in tool builtin.no-comments"), "{text}");
        assert!(text.contains("  What it rejects (the check's own rule): Rejects a line this change adds that is a comment"), "{text}");
        assert!(text.contains("  This project's note: the cleanup tickets remove the comments already in the tree"), "{text}");
        assert!(text.contains("- frontmatter — applies to: repository app — runs as: built-in tool builtin.frontmatter"), "{text}");
        assert!(text.contains("  What it rejects (the check's own rule): Rejects a Markdown file"), "{text}");
    }

    #[test]
    fn a_check_of_a_repository_the_task_has_not_opened_says_so() {
        let text = summary(&project(), &task());
        assert!(text.contains("- docs-tests — applies to: repository docs (this task has not opened it) — runs as: command `./docs.sh`"), "{text}");
        let opened = summary(&project(), &["app".to_owned(), "docs".to_owned()]);
        assert!(opened.contains("- docs-tests — applies to: repository docs — runs as: command `./docs.sh`"), "{opened}");
    }

    #[test]
    fn the_engine_statement_and_the_project_note_are_shown_apart() {
        let facts = facts(&project(), &task());
        let no_comments = facts.iter().find(|f| f.id == "no-comments").expect("the item is a fact");
        let rule_at = no_comments.statement.as_deref().expect("a built-in check describes itself");
        assert!(no_comments.statement_is_the_engine_rule, "{no_comments:?}");
        assert_eq!(no_comments.note.as_deref(), Some("the cleanup tickets remove the comments already in the tree"));
        let text = summary_of(&facts);
        let rule_line = text.lines().find(|l| l.contains(ENGINE_RULE_LABEL)).expect("the engine's rule has its own line");
        let note_line = text.lines().find(|l| l.contains(PROJECT_NOTE_LABEL)).expect("the project's note has its own line");
        assert_ne!(rule_line, note_line, "{text}");
        assert!(rule_line.contains(rule_at), "{text}");
        let project_rule = text.lines().find(|l| l.contains(PROJECT_RULE_LABEL)).expect("a declared check's description has its own line");
        assert!(!project_rule.contains(ENGINE_RULE_LABEL), "{text}");
    }

    #[test]
    fn a_check_with_no_description_appears_by_name_alone() {
        let facts = facts(&project(), &task());
        let legacy = facts.iter().find(|f| f.id == "legacy").expect("the item is a fact");
        assert_eq!(legacy.statement, None, "{legacy:?}");
        let text = summary_of(&facts);
        let line = text.lines().find(|l| l.starts_with("- legacy")).expect("the check is named");
        assert_eq!(line, "- legacy", "{text}");
        assert!(text.contains(NAME_ALONE), "{text}");
    }

    #[test]
    fn an_unknown_built_in_has_no_description_and_appears_by_name_alone() {
        let mut p = project();
        p.verifications.push(Verification { id: "future".into(), repo: Some("*".into()), run: None, tool: Some("builtin.not-there".into()), description: None, note: None, timeout: None, runtime: None, r#use: None, disabled: true });
        let text = summary(&p, &task());
        assert!(text.lines().any(|l| l == "- future"), "{text}");
    }

    #[test]
    fn a_project_with_no_declared_check_says_so() {
        let mut p = project();
        p.verifications.clear();
        assert_eq!(summary(&p, &task()), NONE);
    }

    #[test]
    fn a_refused_declaration_is_named_rather_than_passed_over() {
        let text = summary_at(Some(Path::new("/nonexistent-workspace-for-checks")), &task());
        assert!(text.contains("could not be generated"), "{text}");
        assert!(text.contains("Read the declaration yourself"), "{text}");
        assert!(summary_at(None, &task()).contains("is not registered"));
    }

    #[test]
    fn a_note_that_repeats_the_engine_rule_is_found() {
        let rule = crate::builtin::describe(crate::builtin::NO_COMMENTS).expect("no-comments describes itself");
        let sentence = crate::builtin::description_sentences(&rule).first().cloned().expect("the description has sentences");
        assert!(restates_the_rule(crate::builtin::NO_COMMENTS, &format!("in this project, {sentence}")).is_some());
        assert_eq!(restates_the_rule(crate::builtin::NO_COMMENTS, "the cleanup tickets remove the comments already in the tree"), None);
        assert_eq!(restates_the_rule("builtin.not-there", "anything"), None, "a tool this control plane does not know states no rule to repeat");
    }
}
