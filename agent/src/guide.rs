#![allow(unreachable_pub)]
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use rpi_agent::{AgentError, AgentTool, AgentToolResult, TextContentOrImage, ToolResultPartial};
use rpi_ai::types::{Schema, Tool};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub const VERSION_STAMP: &str = env!("SANDBAR_GUIDE_STAMP");
pub const UNKNOWN_TOPIC: &str = "guide-topic-unknown";
pub const CHECKS_TOPIC: &str = "checks";
pub const CHECKS_TOPIC_SUMMARY: &str = "The checks this task will face: which ones, what each rejects, which repositories they apply to (the same text the round opened with).";

const BUILD: &str = env!("SANDBAR_BUILD");
const TOPIC_DIR: &str = "guide";
const PROJECT_FILE: &str = "sandbar.project";
const USER_KNOWLEDGE: &str = "user";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    pub id: String,
    pub summary: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guide {
    dir: PathBuf,
}

impl Guide {
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn resolve() -> Self {
        if BUILD == "release" {
            if let Some(dir) = release_user_dir() {
                return Self::at(dir);
            }
        } else if let Some(dir) = dev_user_dir() {
            return Self::at(dir);
        }
        Self::at(PathBuf::new())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn topics_dir(&self) -> PathBuf {
        self.dir.join(TOPIC_DIR)
    }

    pub fn topics(&self) -> Vec<Topic> {
        self.topic_files().into_iter().filter_map(|(id, path)| read_topic(id, &path)).collect()
    }

    pub fn topic(&self, id: &str) -> Option<Topic> {
        let id = id.trim();
        if id.is_empty() || id.starts_with('.') || id.contains('/') || id.contains('\\') {
            return None;
        }
        read_topic(id.to_owned(), &self.topics_dir().join(format!("{id}.md")))
    }

    pub fn topic_names(&self) -> String {
        self.topic_names_with(None)
    }

    pub fn topic_names_with(&self, checks: Option<&str>) -> String {
        self.topic_files().into_iter().map(|(id, _)| id).chain(checks.map(|_| CHECKS_TOPIC.to_owned())).collect::<Vec<_>>().join(", ")
    }

    pub fn index(&self) -> String {
        self.index_with(None)
    }

    pub fn index_with(&self, checks: Option<&str>) -> String {
        let topics = self.topics();
        let width = topics.iter().map(|t| t.id.len()).chain(checks.map(|_| CHECKS_TOPIC.len())).max().unwrap_or(0);
        let mut out = format!("sandbar guide, build {VERSION_STAMP}\n\n");
        if topics.is_empty() {
            out.push_str(&format!("no guide documents under {}\n", self.topics_dir().display()));
        }
        for t in &topics {
            out.push_str(&format!("{:width$}  {}\n", t.id, t.summary, width = width));
        }
        if checks.is_some() {
            out.push_str(&format!("{:width$}  {}\n", CHECKS_TOPIC, CHECKS_TOPIC_SUMMARY, width = width));
        }
        out.push_str("\nRead one topic with `sandbar guide <topic>`, `GET /v1/guide/<topic>`, or the `guide` tool with {\"topic\": \"<topic>\"}.\n");
        out
    }

    pub fn unknown_topic(&self, id: &str) -> String {
        self.unknown_topic_with(None, id)
    }

    pub fn unknown_topic_with(&self, checks: Option<&str>, id: &str) -> String {
        let names = self.topic_names_with(checks);
        format!("guide topic {:?} does not exist; the topics are {names}", id.trim())
    }

    pub fn text(&self, name: Option<&str>) -> anyhow::Result<String> {
        match name.map(str::trim).filter(|n| !n.is_empty()) {
            None => Ok(self.index()),
            Some(id) => self.topic(id).map(|t| t.text).ok_or_else(|| anyhow::anyhow!("{UNKNOWN_TOPIC}: {}", self.unknown_topic(id))),
        }
    }

    fn topic_files(&self) -> Vec<(String, PathBuf)> {
        let mut out: Vec<(String, PathBuf)> = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.topics_dir()) else { return out };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|x| x.to_str()) != Some("md") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|x| x.to_str()).map(str::to_owned) else { continue };
            out.push((id, path));
        }
        out.sort();
        out
    }
}

pub fn version_stamp() -> &'static str {
    VERSION_STAMP
}

pub fn declared_user_dir(workspace: &Path) -> Option<PathBuf> {
    let root = workspace.join(PROJECT_FILE);
    let meta = std::fs::symlink_metadata(&root).ok()?;
    let mut files = Vec::new();
    if meta.file_type().is_symlink() {
        files.push(std::fs::canonicalize(&root).ok()?);
    } else if meta.is_file() {
        files.push(root.clone());
        if let Ok(text) = std::fs::read_to_string(&root) {
            if let Ok(value) = text.parse::<toml::Value>() {
                for entry in value.get("include").and_then(toml::Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
                    let Some(entry) = entry.as_str() else { continue };
                    let Some(parent) = root.parent() else { continue };
                    if let Ok(real) = std::fs::canonicalize(parent.join(entry)) {
                        files.push(real);
                    }
                }
            }
        }
    } else {
        return None;
    }
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let Ok(value) = text.parse::<toml::Value>() else { continue };
        let Some(dir) = file.parent() else { continue };
        for k in value.get("knowledges").and_then(toml::Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
            if k.get("id").and_then(toml::Value::as_str) != Some(USER_KNOWLEDGE) {
                continue;
            }
            if let Some(path) = k.get("path").and_then(toml::Value::as_str) {
                return Some(dir.join(path));
            }
        }
    }
    None
}

fn release_user_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let release = exe.parent()?.parent()?;
    let dir = release.join("docs").join("user");
    dir.is_dir().then_some(dir)
}

fn dev_user_dir() -> Option<PathBuf> {
    let repo = PathBuf::from(option_env!("SANDBAR_REPOSITORY")?);
    declared_user_dir(repo.parent()?)
}

fn read_topic(id: String, path: &Path) -> Option<Topic> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(Topic { id, summary: summary_of(&text).unwrap_or_default(), text })
}

fn body_after_front_matter(text: &str) -> &str {
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next() else { return text };
    if first.trim_end() != "---" {
        return text;
    }
    let mut offset = first.len();
    for line in lines {
        let end = offset + line.len();
        if line.trim_end() == "---" {
            return &text[end..];
        }
        offset = end;
    }
    text
}

fn summary_of(text: &str) -> Option<String> {
    let body = body_after_front_matter(text);
    let mut at_title = false;
    let mut out = String::new();
    for line in body.lines() {
        let line = line.trim();
        if !at_title {
            if line.starts_with("# ") {
                at_title = true;
            }
            continue;
        }
        match line.strip_prefix('>') {
            Some(rest) => {
                let rest = rest.trim();
                if !out.is_empty() && !rest.is_empty() {
                    out.push(' ');
                }
                out.push_str(rest);
            }
            None if out.is_empty() && line.is_empty() => {}
            None => break,
        }
    }
    (!out.is_empty()).then_some(out)
}

#[derive(Deserialize, Default)]
struct GuideArgs {
    #[serde(default)]
    topic: Option<String>,
}

struct GuideTool {
    schema: Tool,
    guide: Guide,
    checks: Option<String>,
}

impl GuideTool {
    fn new(guide: Guide, checks: Option<String>) -> Self {
        let checks = checks.filter(|text| !text.trim().is_empty());
        Self {
            schema: Tool {
                name: "guide".into(),
                description: "Read sandbar's shipped guide instead of reading sandbar's source. With a topic, answer with that topic's text (what it is, the one correct way, the refusals by name, a minimal example); with no topic, answer with the index. When unsure how sandbar behaves, use this tool, not the source.".into(),
                parameters: Schema::new(json!({
                    "type": "object",
                    "properties": {
                        "topic": {
                            "type": ["string", "null"],
                            "description": format!("One of {}. Absent: the index.", guide.topic_names_with(checks.as_deref()))
                        }
                    },
                    "additionalProperties": false
                })),
                constrained_sampling: None,
            },
            guide,
            checks,
        }
    }
}

#[async_trait]
impl AgentTool for GuideTool {
    fn schema(&self) -> &Tool {
        &self.schema
    }

    fn label(&self) -> &str {
        "guide"
    }

    async fn execute(
        &self,
        _id: &str,
        params: Value,
        _signal: CancellationToken,
        _on_update: Arc<dyn Fn(ToolResultPartial) + Send + Sync>,
    ) -> Result<AgentToolResult, AgentError> {
        let args: GuideArgs = serde_json::from_value(params).map_err(|e| AgentError::tool(format!("guide arguments do not match the schema: {e}")))?;
        let wanted = args.topic.as_deref().map(str::trim).filter(|t| !t.is_empty());
        let (text, named) = match wanted {
            None => (self.guide.index_with(self.checks.as_deref()), Value::Null),
            Some(id) if id == CHECKS_TOPIC && self.checks.is_some() => (self.checks.clone().unwrap_or_default(), json!(id)),
            Some(id) => match self.guide.topic(id) {
                Some(t) => (t.text, json!(id)),
                None => return Err(AgentError::tool(format!("{UNKNOWN_TOPIC}: {}", self.guide.unknown_topic_with(self.checks.as_deref(), id)))),
            },
        };
        Ok(AgentToolResult {
            content: vec![TextContentOrImage::text(text.clone())],
            details: json!({"topic": named, "guide": text}),
            usage: None,
            added_tool_names: Vec::new(),
            terminate: false,
        })
    }
}

pub fn tool(guide: Guide) -> Arc<dyn AgentTool> {
    Arc::new(GuideTool::new(guide, None))
}

pub fn tool_with_checks(guide: Guide, checks: Option<String>) -> Arc<dyn AgentTool> {
    Arc::new(GuideTool::new(guide, checks))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOPIC: &str = "---\ntitle: \"tasks\"\ncategory: note\nstatus: final\nupdated: 2026-12-10\ntags: [guide]\n---\n\n# tasks\n\n> One tracked unit of work: one brief,\n> one branch, one outcome.\n\n## What it is\n\nA task.\n\n## The one correct way\n\nOpen it.\n\n## Refusals by name\n\n| name |\n|---|\n| `guide-topic-unknown` |\n\n## A minimal example\n\n`sandbar task new`.\n";

    fn a_guide(dir: &Path) -> Guide {
        std::fs::create_dir_all(dir.join("guide")).unwrap();
        std::fs::write(dir.join("guide/tasks.md"), TOPIC).unwrap();
        Guide::at(dir)
    }

    #[test]
    fn a_topic_is_its_file_and_its_one_line_skips_the_front_matter() {
        let d = tempfile::tempdir().unwrap();
        let guide = a_guide(d.path());
        let topic = guide.topic("tasks").expect("the topic");
        assert_eq!(topic.id, "tasks");
        assert_eq!(topic.text, TOPIC, "the served text is the file");
        assert_eq!(topic.summary, "One tracked unit of work: one brief, one branch, one outcome.");
        assert_eq!(guide.topic_names(), "tasks");
        assert!(guide.topic("nope").is_none());
        assert!(guide.topic("../tasks").is_none(), "a topic id is a file stem, never a path");
        assert!(guide.text(Some("tasks")).unwrap().contains("## A minimal example"));
        assert!(guide.text(Some("nope")).unwrap_err().to_string().contains(UNKNOWN_TOPIC));
    }

    #[test]
    fn the_index_names_the_build_the_topic_and_its_one_line() {
        let d = tempfile::tempdir().unwrap();
        let guide = a_guide(d.path());
        let index = guide.index();
        assert!(index.starts_with(&format!("sandbar guide, build {VERSION_STAMP}\n\n")), "{index}");
        assert!(index.contains("tasks  One tracked unit of work: one brief, one branch, one outcome."), "{index}");
        assert_eq!(guide.text(None).unwrap(), index);
        let empty = Guide::at(d.path().join("nothing-here")).index();
        assert!(empty.contains("no guide documents under"), "{empty}");
        assert!(empty.contains("Read one topic with"), "{empty}");
    }

    #[test]
    fn the_checks_topic_is_offered_only_to_a_guide_that_carries_a_rounds_summary() {
        let d = tempfile::tempdir().unwrap();
        let guide = a_guide(d.path());
        assert_eq!(guide.topic_names(), "tasks");
        assert!(!guide.index().contains(CHECKS_TOPIC), "a guide with no round has no such topic");
        assert!(guide.unknown_topic("checks").contains("the topics are tasks"), "{}", guide.unknown_topic("checks"));
        assert_eq!(guide.topic_names_with(Some("a summary")), "tasks, checks");
        let index = guide.index_with(Some("a summary"));
        assert!(index.contains(&format!("checks  {CHECKS_TOPIC_SUMMARY}")), "{index}");
        let names = guide.unknown_topic_with(Some("a summary"), "nope");
        assert!(names.contains("the topics are tasks, checks"), "{names}");
        assert!(guide.topic(CHECKS_TOPIC).is_none(), "the round's summary is not a file on disk");
    }
}
