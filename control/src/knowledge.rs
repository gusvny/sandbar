//! Knowledge files and task history as documents: the front matter they carry, the listing
//! the front-end's Knowledge rail reads, and the one-time backfill command.
//!
//! A file without front matter is still listed (the frontmatter verification is what refuses
//! it); its title comes from the first heading or the file name, and category/status are null.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::Context as _;
use serde::Serialize;

pub use crate::builtin::{parse_front_matter, FrontMatter};
use crate::history::{history_front_matter, HistoryMeta, TokenTotals};
use crate::project::LoadedProject;
use crate::store::{ActivityRow, Store, TaskRow};

/// The id the history path is listed under.
pub const HISTORY_ID: &str = "history";

/// The order categories sort in; a missing/unknown category sorts last.
pub const CATEGORY_ORDER: &[&str] = &["constitution", "spec", "design", "contract", "role", "note", "history"];

/// One entry of `GET /v1/projects/{id}/knowledge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub id: String,
    pub repo: String,
    pub path: String,
    pub title: String,
    pub category: Option<String>,
    pub status: Option<String>,
    pub updated: Option<String>,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

/// A configured knowledge path, resolved on disk.
#[derive(Debug, Clone)]
pub struct KnowledgeRoot {
    pub id: String,
    pub repo: String,
    pub root: PathBuf,
    pub dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Root {
    pub id: String,
    pub repo: String,
    pub path: String,
    pub history: bool,
}

/// Where a project's history lives. The knowledge checkout is what the close writer and the
/// backfill command edit; a project without `[history_as_knowledge]` keeps it locally.
#[derive(Debug, Clone)]
pub enum HistoryPath {
    Knowledge { repo: String, root: PathBuf, dir: PathBuf },
    Local { dir: PathBuf },
}

fn workspace(loaded: &LoadedProject) -> PathBuf {
    PathBuf::from(&loaded.workspace)
}

fn project_dir(loaded: &LoadedProject) -> PathBuf {
    loaded.dir_of("knowledges")
}

/// Lexically clean a path (a missing file has no canonical form yet).
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn canonical_or_normalized(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| normalize(path))
}

fn declared_roots(loaded: &LoadedProject) -> BTreeMap<String, PathBuf> {
    let ws = workspace(loaded);
    let mut roots = BTreeMap::new();
    for r in &loaded.project.repositories {
        roots.insert(r.id.clone(), canonical_or_normalized(&ws.join(&r.id)));
    }
    if loaded.project.history_as_knowledge.is_some() {
        let repo = loaded.history_repo();
        roots.entry(repo.clone()).or_insert_with(|| canonical_or_normalized(&ws.join(repo)));
    }
    roots.entry(loaded.repo.clone()).or_insert_with(|| canonical_or_normalized(&ws.join(&loaded.repo)));
    roots
}

/// The repository (top-level checkout) that holds `path`, and its root.
fn resolve_repo(ws: &Path, roots: &BTreeMap<String, PathBuf>, path: &Path) -> Option<(String, PathBuf)> {
    let abs = canonical_or_normalized(path);
    let mut best: Option<(String, PathBuf)> = None;
    for (id, root) in roots {
        let root = canonical_or_normalized(root);
        if abs == root || abs.starts_with(&root) {
            let better = best.as_ref().map(|(_, r)| root.components().count() > r.components().count()).unwrap_or(true);
            if better {
                best = Some((id.clone(), root));
            }
        }
    }
    if best.is_none() {
        if let Some(root) = abs.ancestors().find(|p| p.join(".git").exists()) {
            let root = canonical_or_normalized(root);
            if let Ok(rel) = root.strip_prefix(ws) {
                if let Some(Component::Normal(first)) = rel.components().next() {
                    best = Some((first.to_string_lossy().into_owned(), root));
                }
            }
        }
    }
    if best.is_none() {
        if let Ok(rel) = abs.strip_prefix(ws) {
            if let Some(Component::Normal(first)) = rel.components().next() {
                let root = canonical_or_normalized(&ws.join(first));
                if root.is_dir() {
                    best = Some((first.to_string_lossy().into_owned(), root));
                }
            }
        }
    }
    best
}

pub fn knowledge_roots(loaded: &LoadedProject) -> anyhow::Result<Vec<KnowledgeRoot>> {
    let ws = workspace(loaded);
    let base = project_dir(loaded);
    let roots = declared_roots(loaded);
    let mut out = Vec::new();
    for k in &loaded.project.knowledges {
        let abs = base.join(&k.path);
        let (repo, root) = resolve_repo(&ws, &roots, &abs)
            .unwrap_or_else(|| (loaded.repo.clone(), canonical_or_normalized(&ws.join(&loaded.repo))));
        out.push(KnowledgeRoot { id: k.id.clone(), repo, root, dir: canonical_or_normalized(&abs) });
    }
    Ok(out)
}

fn inside(root: &Path, dir: &Path) -> Option<String> {
    let rel = dir.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    Some(parts.join("/"))
}

pub fn roots(loaded: &LoadedProject) -> anyhow::Result<Vec<Root>> {
    let mut out = Vec::new();
    for k in knowledge_roots(loaded)? {
        if let Some(path) = inside(&k.root, &k.dir) {
            out.push(Root { id: k.id, repo: k.repo, path, history: false });
        }
    }
    if let HistoryPath::Knowledge { repo, root, dir } = history_path(loaded) {
        if let Some(path) = inside(&root, &dir) {
            out.push(Root { id: HISTORY_ID.to_owned(), repo, path, history: true });
        }
    }
    Ok(out)
}

/// The project's history location, in the same shape the close writer uses: `path` is joined to
/// the repository it names (`<workspace>/<repo>/<path>`).
pub fn history_path(loaded: &LoadedProject) -> HistoryPath {
    let ws = workspace(loaded);
    match &loaded.project.history_as_knowledge {
        Some(h) => {
            let repo = loaded.history_repo();
            let root = canonical_or_normalized(&ws.join(&repo));
            let dir = canonical_or_normalized(&root.join(&h.path));
            HistoryPath::Knowledge { repo, root, dir }
        }
        None => HistoryPath::Local { dir: canonical_or_normalized(&ws.join(".sandbar/history")) },
    }
}

/// Repository roots the read-only file endpoint may serve for this project: every declared
/// repository, the history repository, and the repository holding each knowledge path.
pub fn allowed_repositories(loaded: &LoadedProject) -> BTreeMap<String, PathBuf> {
    let ws = workspace(loaded);
    let mut roots = declared_roots(loaded);
    for k in &loaded.project.knowledges {
        let abs = project_dir(loaded).join(&k.path);
        if let Some((id, root)) = resolve_repo(&ws, &roots, &abs) {
            roots.insert(id, root);
        }
    }
    if let HistoryPath::Knowledge { repo, root, dir } = history_path(loaded) {
        roots.insert(repo.clone(), root.clone());
        if !(dir == root || dir.starts_with(&root)) {
            if let Some((id, root)) = resolve_repo(&ws, &roots, &dir) {
                roots.insert(id, root);
            }
        }
    }
    roots
}

fn is_markdown(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

fn walk_markdown(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if dir.is_file() {
        if is_markdown(dir) {
            out.push(dir.to_path_buf());
        }
        return Ok(());
    }
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let md = e.metadata().or_else(|_| std::fs::symlink_metadata(&path))?;
        if md.is_dir() {
            walk_markdown(&path, out)?;
        } else if md.is_file() && is_markdown(&path) {
            out.push(path);
        }
    }
    Ok(())
}

/// The first heading of a Markdown body, or the file name.
pub fn title_from_text(text: &str, path: &Path) -> String {
    for line in text.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix('#') {
            let title = rest.trim_start_matches('#').trim();
            if !title.is_empty() {
                return title.to_owned();
            }
        }
    }
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn entry_for_file(id: &str, repo: &str, root: &Path, file: &Path, history: bool) -> Entry {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let fm = parse_front_matter(&text);
    let title = fm
        .as_ref()
        .and_then(|f| f.get("title"))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| title_from_text(&text, file));
    let nonempty = |key: &str| fm.as_ref().and_then(|f| f.get(key)).map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    let tags = fm.as_ref().and_then(|f| f.list("tags")).map(|t| t.to_vec()).unwrap_or_default();
    let task = if history {
        nonempty("task").or_else(|| file.file_stem().map(|s| s.to_string_lossy().into_owned()))
    } else {
        None
    };
    let path = file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('\\', "/");
    Entry {
        id: id.to_owned(),
        repo: repo.to_owned(),
        path,
        title,
        category: nonempty("category"),
        status: nonempty("status"),
        updated: nonempty("updated"),
        tags,
        task,
    }
}

fn category_rank(category: Option<&str>) -> usize {
    category
        .and_then(|c| CATEGORY_ORDER.iter().position(|x| *x == c))
        .unwrap_or(CATEGORY_ORDER.len())
}

/// Every knowledge entry of the project, sorted by category order and then newest update.
pub fn entries(loaded: &LoadedProject) -> anyhow::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for k in knowledge_roots(loaded)? {
        let mut files = Vec::new();
        walk_markdown(&k.dir, &mut files).with_context(|| format!("cannot list knowledge path {}", k.dir.display()))?;
        files.sort();
        for file in files {
            out.push(entry_for_file(&k.id, &k.repo, &k.root, &file, false));
        }
    }
    if let HistoryPath::Knowledge { repo, root, dir } = history_path(loaded) {
        let mut files = Vec::new();
        walk_markdown(&dir, &mut files).with_context(|| format!("cannot list history path {}", dir.display()))?;
        files.sort();
        for file in files {
            out.push(entry_for_file(HISTORY_ID, &repo, &root, &file, true));
        }
    }
    out.sort_by(|a, b| {
        category_rank(a.category.as_deref())
            .cmp(&category_rank(b.category.as_deref()))
            .then_with(|| match (&b.updated, &a.updated) {
                (Some(x), Some(y)) => x.cmp(y),
                (Some(_), None) => std::cmp::Ordering::Greater,
                (None, Some(_)) => std::cmp::Ordering::Less,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.repo.cmp(&b.repo))
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(out)
}

fn date_of(iso: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|d| d.format("%Y-%m-%d").to_string())
        .or_else(|| (iso.len() >= 10).then(|| iso[..10].to_owned()).filter(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()))
}

fn iso_datetime(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso)
        .map(|d| d.with_timezone(&chrono::Utc).to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|_| iso.to_owned())
}

fn file_date(path: &Path) -> String {
    path.metadata()
        .and_then(|m| m.modified())
        .map(chrono::DateTime::<chrono::Utc>::from)
        .unwrap_or_else(|_| chrono::Utc::now())
        .format("%Y-%m-%d")
        .to_string()
}

fn task_meta(task: &TaskRow, acts: &[ActivityRow], path: &Path) -> HistoryMeta {
    let close = acts.iter().rev().find(|a| a.kind == "close");
    let closed_raw = close.map(|a| a.started_at.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| task.modified_at.clone());
    let status = task.close_state.clone().or_else(|| {
        close.and_then(|a| a.status.as_deref()).and_then(|s| {
            if s.starts_with("completed") {
                Some("completed".to_owned())
            } else if s.starts_with("canceled") {
                Some("canceled".to_owned())
            } else {
                None
            }
        })
    });
    let mut totals = TokenTotals::default();
    let mut duration_s = 0.0;
    for a in acts {
        totals.add(a.tokens.as_ref());
        if a.kind == "agent" || a.kind.starts_with("verify") {
            duration_s += a.elapsed_s.unwrap_or(0.0);
        }
    }
    let model = acts
        .iter()
        .rev()
        .find(|a| a.kind == "agent")
        .and_then(|a| a.result.as_ref())
        .and_then(|r| r.get("model"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let commits = task
        .worktrees
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|w| {
                    let repo = w.get("repo").and_then(serde_json::Value::as_str)?;
                    let commit = w.get("commit").and_then(serde_json::Value::as_str).filter(|c| !c.is_empty())?;
                    Some(format!("{repo}:{commit}"))
                })
                .collect()
        })
        .unwrap_or_default();
    HistoryMeta {
        title: task.title.clone(),
        status,
        updated: date_of(&closed_raw).unwrap_or_else(|| file_date(path)),
        task: task.id.clone(),
        project: task.project.clone(),
        closed_at: iso_datetime(&closed_raw),
        model,
        commits,
        approved_by: None,
        duration_s,
        tokens: totals,
        tags: Vec::new(),
        comment: None,
        include_facts: true,
    }
}

fn missing_task_meta(task_id: &str, path: &Path, text: &str) -> HistoryMeta {
    HistoryMeta {
        title: title_from_text(text, path),
        status: None,
        updated: file_date(path),
        task: task_id.to_owned(),
        project: String::new(),
        closed_at: String::new(),
        model: String::new(),
        commits: Vec::new(),
        approved_by: None,
        duration_s: 0.0,
        tokens: TokenTotals::default(),
        tags: Vec::new(),
        comment: Some(format!("task record not found: {task_id}")),
        include_facts: false,
    }
}

/// One history file the backfill looked at. `new_text` is set only when front matter would
/// be added; a file that already has front matter is left untouched.
#[derive(Debug, Clone)]
pub struct BackfillFile {
    pub path: PathBuf,
    pub task_id: String,
    pub found: bool,
    pub new_text: Option<String>,
    pub reason: String,
}

/// Plan the backfill of every `.md` file under the project's history path. Nothing is written.
pub fn plan_backfill(loaded: &LoadedProject, store: &Store) -> anyhow::Result<Vec<BackfillFile>> {
    let dir = match history_path(loaded) {
        HistoryPath::Knowledge { dir, .. } | HistoryPath::Local { dir } => dir,
    };
    let mut files = Vec::new();
    walk_markdown(&dir, &mut files).with_context(|| format!("cannot list history path {}", dir.display()))?;
    files.sort();
    let mut out = Vec::new();
    for path in files {
        let task_id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        if parse_front_matter(&text).is_some() {
            out.push(BackfillFile { path, task_id, found: true, new_text: None, reason: "already has front matter".into() });
            continue;
        }
        let task = store.task(&task_id)?;
        let found = task.is_some();
        let meta = match task {
            Some(t) => {
                let acts = store.activities_of(&task_id)?;
                task_meta(&t, &acts, &path)
            }
            None => missing_task_meta(&task_id, &path, &text),
        };
        let new_text = format!("{}{}", history_front_matter(&meta), text);
        out.push(BackfillFile {
            path,
            task_id,
            found,
            new_text: Some(new_text),
            reason: if found { "add front matter".into() } else { "add front matter (task record not found)".into() },
        });
    }
    Ok(out)
}

/// Write the planned front matter. Commits nothing: the reviewer lands the change on record.
pub fn apply_backfill(plan: &[BackfillFile]) -> anyhow::Result<usize> {
    let mut changed = 0;
    for f in plan {
        if let Some(text) = &f.new_text {
            std::fs::write(&f.path, text).with_context(|| format!("cannot write {}", f.path.display()))?;
            changed += 1;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{HistoryAsKnowledge, Knowledge, ProjectFile, Repository};
    use serde_json::json;

    fn loaded(dir: &Path) -> LoadedProject {
        let ws = dir.join("ws");
        let app = ws.join("app");
        let lib = ws.join("lib");
        std::fs::create_dir_all(app.join("docs")).unwrap();
        std::fs::create_dir_all(app.join("history/202611")).unwrap();
        std::fs::create_dir_all(lib.join("docs")).unwrap();
        let project = ProjectFile {
            version: 1,
            name: "demo".into(),
            repositories: vec![
                Repository { id: "app".into(), branch: "main".into(), mode: "fast-forward".into() },
                Repository { id: "lib".into(), branch: "main".into(), mode: "fast-forward".into() },
            ],
            workflows: BTreeMap::new(),
            verifications: Vec::new(),
            roles: json!({}),
            sessions: None,
            bots: None,
            knowledges: vec![
                Knowledge { id: "design".into(), path: "docs".into() },
                Knowledge { id: "specs".into(), path: "../lib/docs".into() },
            ],
            history_as_knowledge: Some(HistoryAsKnowledge { repo: Some("app".into()), path: "history".into() }),
        };
        LoadedProject {
            name: "demo".into(),
            workspace: ws.to_string_lossy().into_owned(),
            file: app.join("sandbar.project").to_string_lossy().into_owned(),
            repo: "app".into(),
            commit: String::new(),
            branch: "main".into(),
            file_text: String::new(), declaration: String::new(),
            overrides: Vec::new(),
            project,
            origins: BTreeMap::new(),
            origin_files: BTreeMap::new(),
        }
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn the_history_path_is_relative_to_the_repository() {
        // `path = "history"` with `repo = "app"` is `<workspace>/app/history`: the directory
        // inside the repository, not `<workspace>/history` (which is what made a declaration
        // spelled the natural way fail its close after the landing, 261203-Uvhy).
        let d = crate::test_dir("knowledge-history-relative");
        let l = loaded(&d);
        match history_path(&l) {
            HistoryPath::Knowledge { repo, root, dir } => {
                let ws = std::fs::canonicalize(&l.workspace).unwrap();
                assert_eq!(repo, "app");
                assert_eq!(root, ws.join("app"));
                assert_eq!(dir, ws.join("app/history"));
                assert!(dir.starts_with(&root), "the history path is inside the repository");
            }
            other => panic!("a knowledge history is expected: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_roots_are_the_declared_knowledge_paths_and_the_history_path_inside_their_repositories() {
        let d = crate::test_dir("knowledge-roots");
        let l = loaded(&d);
        let r = roots(&l).unwrap();
        let shape: Vec<(&str, &str, &str, bool)> = r.iter().map(|x| (x.id.as_str(), x.repo.as_str(), x.path.as_str(), x.history)).collect();
        assert_eq!(
            shape,
            vec![("design", "app", "docs", false), ("specs", "lib", "docs", false), (HISTORY_ID, "app", "history", true)],
            "a knowledge path is rooted where it sits inside the repository that holds it, not at that repository: {r:?}"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn entries_sort_by_category_then_newest_and_read_two_repositories() {
        let d = crate::test_dir("knowledge-entries");
        let l = loaded(&d);
        let ws = PathBuf::from(&l.workspace);
        write(&ws.join("app/docs/design-old.md"), "---\ntitle: Old design\ncategory: design\nstatus: final\nupdated: 2026-01-01\ntags: [a, b]\n---\n\n# Old\n");
        write(&ws.join("app/docs/design-new.md"), "---\ntitle: New design\ncategory: design\nstatus: draft\nupdated: 2026-02-01\ntags: []\n---\n\n# New\n");
        write(&ws.join("lib/docs/spec.md"), "---\ntitle: A spec\ncategory: spec\nstatus: final\nupdated: 2026-03-01\n---\n\n# Spec\n");
        write(&ws.join("app/history/202611/t1.md"), "---\ntitle: Did a thing\ncategory: history\nstatus: completed\nupdated: 2026-04-01\ntask: t1\n---\n\n# Task t1\n");
        write(&ws.join("app/docs/plain.md"), "# Plain note\n\nNo front matter here.\n");
        let e = entries(&l).unwrap();
        let titles: Vec<&str> = e.iter().map(|x| x.title.as_str()).collect();
        assert_eq!(titles, ["A spec", "New design", "Old design", "Did a thing", "Plain note"], "{e:#?}");
        let spec = e.iter().find(|x| x.id == "specs").unwrap();
        assert_eq!((spec.repo.as_str(), spec.path.as_str()), ("lib", "docs/spec.md"));
        let design = e.iter().find(|x| x.title == "New design").unwrap();
        assert_eq!((design.repo.as_str(), design.path.as_str(), design.tags.len()), ("app", "docs/design-new.md", 0));
        let history = e.iter().find(|x| x.id == HISTORY_ID).unwrap();
        assert_eq!((history.repo.as_str(), history.path.as_str(), history.task.as_deref()), ("app", "history/202611/t1.md", Some("t1")));
        let plain = e.iter().find(|x| x.title == "Plain note").unwrap();
        assert_eq!((plain.category.as_deref(), plain.status.as_deref(), plain.updated.as_deref()), (None, None, None));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_still_listed() {
        let d = crate::test_dir("knowledge-unreadable");
        let l = loaded(&d);
        let ws = PathBuf::from(&l.workspace);
        write(&ws.join("app/docs/fine.md"), "---\ntitle: Fine\ncategory: design\nstatus: final\nupdated: 2026-01-01\n---\n\n# Fine\n");
        std::fs::write(ws.join("app/docs/broken.md"), [0xff, 0xfe, 0x00]).unwrap();
        let e = entries(&l).unwrap();
        let broken = e.iter().find(|x| x.path == "docs/broken.md").expect("a file the server cannot read is listed, not hidden");
        assert_eq!(broken.title, "broken.md");
        assert!(broken.category.is_none() && broken.status.is_none() && broken.updated.is_none());
        assert_eq!(e.iter().filter(|x| x.path == "docs/fine.md").count(), 1, "the rest of the knowledge is listed too");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_parser_reads_inline_lists_and_ignores_unknown_keys() {
        let text = "---\ntitle: A note\ncategory: note\nstatus: final\nupdated: 2026-01-02\ntags: [history, cost]\nfuture: ignored value\n---\n\n# Body\n";
        let fm = parse_front_matter(text).unwrap();
        assert_eq!(fm.get("title"), Some("A note"));
        assert_eq!(fm.list("tags"), Some(["history".to_owned(), "cost".to_owned()].as_slice()));
        assert_eq!(fm.get("future"), Some("ignored value"));
        let e = crate::builtin::check_frontmatter("x.md", text);
        assert!(e.is_empty(), "unknown keys do not make a file red: {e:?}");
    }

    #[test]
    fn backfill_adds_missing_front_matter_leaves_an_existing_one_and_dry_run_writes_nothing() {
        let d = crate::test_dir("knowledge-backfill");
        let l = loaded(&d);
        // The history path is canonicalized, which resolves a symlinked temp directory (macOS's
        // /var, a linked /tmp): use its canonical form so the scratch files and the plan agree.
        let ws = std::fs::canonicalize(&l.workspace).unwrap();
        let plain = ws.join("app/history/202611/t1.md");
        let with = ws.join("app/history/202611/t2.md");
        let missing = ws.join("app/history/202611/unknown.md");
        write(&plain, "# Task t1 — Something\n\nThe body.\n");
        write(&with, "---\ntitle: Already\ncategory: history\nstatus: completed\nupdated: 2026-01-01\ntags: []\n---\n\n# Task t2\n");
        write(&missing, "# A lost task\n\nBody.\n");
        let store = Store::open(&d.join("home")).unwrap();
        store.insert_task(&TaskRow {
            id: "t1".into(),
            project: "demo".into(),
            created_by: "host".into(),
            owner: None,
            created_at: "2026-01-01T00:00:00Z".into(),
            tags: json!([]),
            title: "Something".into(),
            desc: "d".into(),
            spec_files: json!([]),
            model_overrides: json!({}),
            workflow: "quickdev".into(),
            workflow_id: Some("wf".into()),
            worktrees: json!([{"repo":"app","branch":"main","base_commit":"b","commit":"abc"}]),
            rounds: 0,
            close_state: Some("completed".into()),
            modified_at: "2026-01-03T12:00:00Z".into(), interrupts: 0, bases: serde_json::json!({}),
        }).unwrap();
        let agent = store.start_activity("t1", "agent", Some(1)).unwrap();
        store.finish_activity(agent, 5.0, "done", Some(&json!({"input":10,"output":2,"cached":3})), Some(1)).unwrap();
        store.set_activity_result(agent, &json!({"status":"done","model":"deepseek-v4-flash"})).unwrap();
        let verify = store.start_activity("t1", "verify:tests", Some(1)).unwrap();
        store.finish_activity(verify, 0.5, "green", None, None).unwrap();
        let close = store.start_activity("t1", "close", Some(1)).unwrap();
        store.finish_activity(close, 0.0, "completed", None, None).unwrap();
        let before = std::fs::read_to_string(&plain).unwrap();
        let before_with = std::fs::read_to_string(&with).unwrap();
        let plan = plan_backfill(&l, &store).unwrap();
        assert_eq!(std::fs::read_to_string(&plain).unwrap(), before, "planning writes nothing");
        assert_eq!(std::fs::read_to_string(&with).unwrap(), before_with, "planning writes nothing");
        let p = plan.iter().find(|f| f.path == plain).unwrap();
        let text = p.new_text.as_deref().expect("front matter is added");
        assert!(text.starts_with("---\ntitle: Something\ncategory: history\nstatus: completed\n"), "{text}");
        assert!(text.contains("task: t1") && text.contains("project: demo"), "{text}");
        assert!(text.contains("commits: [app:abc]"), "{text}");
        assert!(text.contains("duration_s: 5.50"), "{text}");
        assert!(text.contains("tokens: {input: 10, output: 2, cached: 3}"), "{text}");
        assert!(text.contains("model: deepseek-v4-flash"), "{text}");
        assert!(text.ends_with(&before), "the body is unchanged");
        let w = plan.iter().find(|f| f.path == with).unwrap();
        assert!(w.new_text.is_none(), "a file with front matter is not touched");
        let m = plan.iter().find(|f| f.path == missing).unwrap();
        let mt = m.new_text.as_deref().unwrap();
        assert!(mt.contains("title: A lost task") && mt.contains("category: history") && mt.contains("tags: []"), "{mt}");
        assert!(!mt.contains("status:"), "no invented status without a task: {mt}");
        assert!(mt.contains("task record not found: unknown"), "{mt}");
        assert!(!mt.contains("\ntask: "), "a missing task gets no facts: {mt}");
        assert_eq!(apply_backfill(&plan).unwrap(), 2);
        assert!(std::fs::read_to_string(&plain).unwrap().starts_with("---\n"));
        assert_eq!(std::fs::read_to_string(&with).unwrap(), before_with);
        let _ = std::fs::remove_dir_all(d);
    }
}
