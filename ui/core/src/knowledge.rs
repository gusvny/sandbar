use crate::filetree::natural_cmp;
use crate::model::{FileEntry, KnowledgeEntry, KnowledgeRoot, Project, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The categories in the order the rail shows them; one not named here goes last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    Constitution,
    Spec,
    Design,
    Contract,
    Role,
    Note,
    History,
    Other,
}

impl Category {
    pub fn parse(s: &str) -> Category {
        match s {
            "constitution" => Category::Constitution,
            "spec" => Category::Spec,
            "design" => Category::Design,
            "contract" => Category::Contract,
            "role" => Category::Role,
            "note" => Category::Note,
            "history" => Category::History,
            _ => Category::Other,
        }
    }

    pub fn heading(self) -> &'static str {
        match self {
            Category::Constitution => "know.cat.constitution",
            Category::Spec => "know.cat.spec",
            Category::Design => "know.cat.design",
            Category::Contract => "know.cat.contract",
            Category::Role => "know.cat.role",
            Category::Note => "know.cat.note",
            Category::History => "know.cat.history",
            Category::Other => "know.cat.other",
        }
    }
}

/// How a row's status is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// final: a filled dot.
    Filled,
    /// draft or discussion: a hollow dot.
    Hollow,
    /// retired: struck through.
    Struck,
}

/// The status mark of an entry: history entries go by completed/canceled (struck when
/// canceled), the others by final/draft/discussion/retired. An unknown status is hollow.
pub fn mark(category: Category, status: &str) -> Mark {
    if category == Category::History {
        return match status {
            "completed" => Mark::Filled,
            "canceled" | "cancelled" => Mark::Struck,
            _ => Mark::Hollow,
        };
    }
    match status {
        "final" => Mark::Filled,
        "retired" => Mark::Struck,
        _ => Mark::Hollow,
    }
}

/// Which entries the segment shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Specs,
    Design,
    History,
}

impl Filter {
    /// The string-table id of the filter control.
    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "know.filter.all",
            Filter::Specs => "know.filter.specs",
            Filter::Design => "know.filter.design",
            Filter::History => "know.filter.history",
        }
    }

    pub fn all() -> [Filter; 4] {
        [Filter::All, Filter::Specs, Filter::Design, Filter::History]
    }

    fn keeps(self, e: &KnowledgeEntry) -> bool {
        let c = Category::parse(&e.category);
        match self {
            Filter::All => true,
            // Specs: the specs and the constitution (the rules a task is held to).
            Filter::Specs => matches!(c, Category::Spec | Category::Constitution),
            // Design: the design docs and the contracts.
            Filter::Design => matches!(c, Category::Design | Category::Contract),
            Filter::History => c == Category::History,
        }
    }
}

/// How long the search box waits after the last keystroke before the list follows it.
pub const SETTLE_MS: u64 = 150;

/// Whether a search is in effect (the box holds something).
pub fn searching(text: &str) -> bool {
    !text.trim().is_empty()
}

/// The text filter: case-insensitive, over the title, the tags, (for history) the task id,
/// the entry id and the body. `body_lower` is the document's body as the search holds it
/// (lowercased once, when it was read), so a frame over a large knowledge does not lowercase
/// every document again. Several words must all be found; an empty filter keeps everything.
pub fn matches_text(e: &KnowledgeEntry, text: &str, body_lower: Option<&str>) -> bool {
    let task = e.task.as_deref().unwrap_or("");
    let meta = format!("{} {} {} {} ", e.title, e.tags.join(" "), task, e.id).to_lowercase();
    text.split_whitespace().all(|w| {
        let w = w.to_lowercase();
        meta.contains(&w) || body_lower.is_some_and(|body| body.contains(&w))
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    pub repo: String,
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub dir: bool,
    pub open: bool,
    pub expandable: bool,
    pub entry: Option<KnowledgeEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct Folders {
    pub listings: BTreeMap<String, Vec<FileEntry>>,
    pub open: BTreeSet<String>,
    pub seeded: BTreeSet<String>,
}

pub fn folder_id(repo: &str, path: &str) -> String {
    format!("{repo}:{path}")
}

pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

#[derive(Debug, Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    files: BTreeMap<String, KnowledgeEntry>,
}

impl Dir {
    fn add(&mut self, parts: &[&str], entry: &KnowledgeEntry) {
        match parts.split_first() {
            Some((head, rest)) if !rest.is_empty() => self.dirs.entry((*head).to_owned()).or_default().add(rest, entry),
            Some((head, _)) => {
                self.files.insert((*head).to_owned(), entry.clone());
            }
            None => {}
        }
    }
}

pub fn matches(entries: &[KnowledgeEntry], filter: Filter, text: &str, bodies: &BTreeMap<String, String>) -> Vec<KnowledgeEntry> {
    entries.iter().filter(|e| filter.keeps(e) && matches_text(e, text, bodies.get(&row_id(e)).map(String::as_str))).cloned().collect()
}

fn under<'a>(root: &str, path: &'a str) -> Option<&'a str> {
    if root.is_empty() {
        return Some(path);
    }
    path.strip_prefix(root)?.strip_prefix('/')
}

fn root_name(root: &KnowledgeRoot) -> String {
    if root.path.is_empty() { root.repo.clone() } else { root.path.clone() }
}

pub fn top_roots(roots: &[KnowledgeRoot]) -> Vec<KnowledgeRoot> {
    let clean: Vec<KnowledgeRoot> = roots.iter().map(|r| KnowledgeRoot { path: r.path.trim_matches('/').to_owned(), ..r.clone() }).collect();
    let mut out: Vec<KnowledgeRoot> = clean
        .iter()
        .enumerate()
        .filter(|(i, r)| !clean.iter().enumerate().any(|(j, o)| j != *i && o.repo == r.repo && (under(&o.path, &r.path).is_some() || (o.path == r.path && j < *i))))
        .map(|(_, r)| r.clone())
        .collect();
    out.sort_by(|a, b| natural_cmp(&root_name(a), &root_name(b)).then_with(|| natural_cmp(&a.repo, &b.repo)).then_with(|| natural_cmp(&a.path, &b.path)));
    out
}

fn covered(root: &KnowledgeRoot, e: &KnowledgeEntry) -> bool {
    e.repo == root.repo && (e.path == root.path || under(&root.path, &e.path).is_some())
}

pub fn rows(
    entries: &[KnowledgeEntry],
    filter: Filter,
    text: &str,
    bodies: &BTreeMap<String, String>,
    folders: &BTreeMap<String, Folders>,
    roots: Option<&[KnowledgeRoot]>,
    history: Option<(&str, &str)>,
    history_folded: bool,
) -> Vec<Row> {
    let mut kept = matches(entries, filter, text, bodies);
    if searching(text) {
        kept.sort_by(|a, b| natural_cmp(&a.repo, &b.repo).then_with(|| natural_cmp(&a.path, &b.path)));
        return kept
            .into_iter()
            .map(|e| Row { id: row_id(&e), repo: e.repo.clone(), path: e.path.clone(), name: file_name(&e.path).to_owned(), depth: 0, dir: false, open: false, expandable: false, entry: Some(e) })
            .collect();
    }
    let mut out = Vec::new();
    let Some(roots) = roots else {
        let mut roots: BTreeMap<String, Dir> = BTreeMap::new();
        for e in &kept {
            let parts: Vec<&str> = e.path.split('/').filter(|p| !p.is_empty()).collect();
            if parts.is_empty() {
                continue;
            }
            roots.entry(e.repo.clone()).or_default().add(&parts, e);
        }
        for (repo, dir) in &roots {
            let tree = folders.get(repo);
            let open = tree.map_or(true, |f| f.open.contains(""));
            out.push(Row { id: folder_id(repo, ""), repo: repo.clone(), path: String::new(), name: repo.clone(), depth: 0, dir: true, open, expandable: true, entry: None });
            if open {
                walk(repo, "", dir, 1, tree, history, history_folded, &mut out);
            }
        }
        return out;
    };
    let mut left: Vec<&KnowledgeEntry> = kept.iter().collect();
    for root in top_roots(roots) {
        let tree = folders.get(&root.repo);
        let mine: Vec<&KnowledgeEntry> = left.iter().copied().filter(|e| covered(&root, e)).collect();
        left.retain(|e| !covered(&root, e));
        if let Some(e) = mine.iter().find(|e| e.path == root.path) {
            out.push(Row { id: row_id(e), repo: root.repo.clone(), path: root.path.clone(), name: file_name(&root.path).to_owned(), depth: 0, dir: false, open: false, expandable: false, entry: Some((*e).clone()) });
            continue;
        }
        let mut dir = Dir::default();
        for e in &mine {
            if let Some(rel) = under(&root.path, &e.path) {
                let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
                dir.add(&parts, e);
            }
        }
        let is_history = root.history || history.is_some_and(|(hrepo, hpath)| hrepo == root.repo && hpath == root.path);
        let open = if is_history { !history_folded } else { tree.map_or(true, |f| f.open.contains(&root.path)) };
        out.push(Row { id: folder_id(&root.repo, &root.path), repo: root.repo.clone(), path: root.path.clone(), name: root_name(&root), depth: 0, dir: true, open, expandable: true, entry: None });
        if open {
            walk(&root.repo, &root.path, &dir, 1, tree, history, history_folded, &mut out);
        }
    }
    if !left.is_empty() {
        let mut roots: BTreeMap<String, Dir> = BTreeMap::new();
        for e in &left {
            let parts: Vec<&str> = e.path.split('/').filter(|p| !p.is_empty()).collect();
            if parts.is_empty() {
                continue;
            }
            roots.entry(e.repo.clone()).or_default().add(&parts, e);
        }
        for (repo, dir) in &roots {
            let tree = folders.get(repo);
            let open = tree.map_or(true, |f| f.open.contains(""));
            out.push(Row { id: folder_id(repo, ""), repo: repo.clone(), path: String::new(), name: repo.clone(), depth: 0, dir: true, open, expandable: true, entry: None });
            if open {
                walk(repo, "", dir, 1, tree, history, history_folded, &mut out);
            }
        }
    }
    out
}

fn walk(repo: &str, path: &str, dir: &Dir, depth: usize, tree: Option<&Folders>, history: Option<(&str, &str)>, history_folded: bool, out: &mut Vec<Row>) {
    let listing = tree.and_then(|f| f.listings.get(path));
    let mut dirs: BTreeSet<String> = dir.dirs.keys().cloned().collect();
    let mut files: BTreeMap<String, Option<KnowledgeEntry>> = dir.files.iter().map(|(name, e)| (name.clone(), Some(e.clone()))).collect();
    if let Some(list) = listing {
        for e in list {
            if e.kind == "dir" {
                if e.name == ".git" || e.name == ".sandbar" {
                    continue;
                }
                dirs.insert(e.name.clone());
            } else {
                files.entry(e.name.clone()).or_insert(None);
            }
        }
    }
    let mut dir_names: Vec<String> = dirs.into_iter().collect();
    dir_names.sort_by(|a, b| natural_cmp(a, b));
    let mut file_names: Vec<String> = files.keys().cloned().collect();
    file_names.sort_by(|a, b| natural_cmp(a, b));
    for name in dir_names {
        let full = join(path, &name);
        let is_history = history.is_some_and(|(hrepo, hpath)| hrepo == repo && hpath == full);
        let open = if is_history { !history_folded } else { tree.is_some_and(|f| f.open.contains(&full)) };
        let opaque = listing.and_then(|l| l.iter().find(|e| e.name == name)).is_some_and(|e| e.opaque);
        out.push(Row { id: folder_id(repo, &full), repo: repo.to_owned(), path: full.clone(), name: name.clone(), depth, dir: true, open, expandable: !opaque, entry: None });
        if open && !opaque {
            walk(repo, &full, dir.dirs.get(&name).unwrap_or(&Dir::default()), depth + 1, tree, history, history_folded, out);
        }
    }
    for name in file_names {
        let full = join(path, &name);
        let entry = files.get(&name).cloned().flatten();
        out.push(Row { id: folder_id(repo, &full), repo: repo.to_owned(), path: full, name, depth, dir: false, open: false, expandable: false, entry });
    }
}

pub fn history_dir(project: &Project) -> Option<(String, String)> {
    let h = project.project.get("history_as_knowledge")?;
    let path = h.get("path").and_then(Value::as_str).map(str::trim).filter(|p| !p.is_empty())?;
    let repo = h.get("repo").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned).unwrap_or_else(|| project.repo.clone());
    Some((repo, path.trim_matches('/').to_owned()))
}

pub fn visible_ids(rows: &[Row]) -> Vec<String> {
    rows.iter().map(|r| r.id.clone()).collect()
}

pub fn match_count(rows: &[Row]) -> usize {
    rows.iter().filter(|r| r.entry.is_some()).count()
}

/// The body a reader shows: the file without its YAML front matter (the header above the
/// body already says the title, the category, the status and the tags). A file whose
/// front matter is not closed, or which has none, is shown whole.
pub fn body(text: &str) -> &str {
    let mut lines = text.split_inclusive('\n');
    match lines.next() {
        Some(first) if first.trim_end() == "---" => {
            // Offset in `text` of what follows the first line.
            let rest = &text[first.len()..];
            match rest.find("\n---") {
                Some(i) => rest[i + 4..].trim_start_matches(['\r', '\n']),
                None => text,
            }
        }
        _ => text,
    }
}

/// A row's id: its repository and path (the entry id repeats across files of one knowledge).
pub fn row_id(e: &KnowledgeEntry) -> String {
    format!("{}:{}", e.repo, e.path)
}

/// The title a history row shows: the task's title, else the entry's.
pub fn row_title(e: &KnowledgeEntry) -> &str {
    if e.title.trim().is_empty() { &e.id } else { &e.title }
}

/// The keyboard walk over the visible rows (wrapping), shared with the task list.
pub fn moved_selection(ids: &[String], current: Option<&str>, delta: i32) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let n = ids.len() as i32;
    let i = match current.and_then(|c| ids.iter().position(|x| x == c)) {
        Some(i) => (i as i32 + delta).rem_euclid(n),
        None => 0,
    };
    ids.get(i as usize).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(category: &str, path: &str, status: &str, updated: &str, title: &str, tags: &[&str], task: &str) -> KnowledgeEntry {
        KnowledgeEntry {
            id: "k".into(),
            repo: "knowledge".into(),
            path: path.into(),
            title: title.into(),
            category: category.into(),
            status: status.into(),
            updated: updated.into(),
            tags: tags.iter().map(|s| s.to_string()).collect(),
            task: if task.is_empty() { None } else { Some(task.into()) },
        }
    }

    fn root(repo: &str, path: &str, history: bool) -> KnowledgeRoot {
        KnowledgeRoot { id: "k".into(), repo: repo.into(), path: path.into(), history }
    }

    #[test]
    fn the_tree_puts_folders_first_then_files_and_nests_both_levels() {
        let es = vec![
            e("spec", "internal/spec/b.md", "final", "2026-12-01", "B", &[], ""),
            e("spec", "internal/spec/a.md", "final", "2026-12-01", "A", &[], ""),
            e("design", "internal/design/x.md", "draft", "2026-11-01", "X", &[], ""),
            e("note", "README.md", "final", "2026-10-01", "Read", &[], ""),
        ];
        let mut folders = BTreeMap::new();
        let mut tree = Folders::default();
        tree.open.insert(String::new());
        tree.open.insert("internal".to_string());
        tree.open.insert("internal/spec".to_string());
        folders.insert("knowledge".to_string(), tree);
        let roots = [root("knowledge", "", false)];
        let r = rows(&es, Filter::All, "", &BTreeMap::new(), &folders, Some(&roots), None, true);
        let shape: Vec<(&str, usize, bool, bool)> = r.iter().map(|r| (r.path.as_str(), r.depth, r.dir, r.open)).collect();
        assert_eq!(
            shape,
            vec![
                ("", 0, true, true),
                ("internal", 1, true, true),
                ("internal/design", 2, true, false),
                ("internal/spec", 2, true, true),
                ("internal/spec/a.md", 3, false, false),
                ("internal/spec/b.md", 3, false, false),
                ("README.md", 1, false, false),
            ],
            "folders before files, each in name order, and both levels of the nesting are drawn"
        );
        assert_eq!(r[4].entry.as_ref().map(|e| e.title.as_str()), Some("A"));
        assert_eq!(r[4].name, "a.md");
        assert!(r[2].expandable);
        assert_eq!(match_count(&r), 3);
    }

    #[test]
    fn a_folded_folder_hides_its_files_until_it_is_opened() {
        let es = vec![e("spec", "internal/spec/a.md", "final", "2026-12-01", "A", &[], "")];
        let mut folders = BTreeMap::new();
        let mut tree = Folders::default();
        tree.open.insert(String::new());
        folders.insert("knowledge".to_string(), tree);
        let roots = [root("knowledge", "", false)];
        let r = rows(&es, Filter::All, "", &BTreeMap::new(), &folders, Some(&roots), None, true);
        assert_eq!(visible_ids(&r), vec!["knowledge:", "knowledge:internal"], "the file sits in a folder nobody opened");
        folders.get_mut("knowledge").unwrap().open.insert("internal".to_string());
        let r = rows(&es, Filter::All, "", &BTreeMap::new(), &folders, Some(&roots), None, true);
        assert_eq!(visible_ids(&r), vec!["knowledge:", "knowledge:internal", "knowledge:internal/spec"]);
    }

    #[test]
    fn the_filter_finds_a_file_in_a_folded_folder_and_shows_its_path() {
        let es = vec![
            e("spec", "internal/spec/a.md", "final", "2026-12-01", "A", &[], ""),
            e("design", "internal/design/x.md", "draft", "2026-11-01", "X", &[], ""),
        ];
        let mut folders = BTreeMap::new();
        let mut tree = Folders::default();
        tree.open.insert(String::new());
        folders.insert("knowledge".to_string(), tree);
        let roots = [root("knowledge", "", false)];
        let r = rows(&es, Filter::All, "a", &BTreeMap::new(), &folders, Some(&roots), None, true);
        assert_eq!(visible_ids(&r), vec!["knowledge:internal/spec/a.md"], "the match is shown though its folder is folded");
        assert_eq!(r[0].path, "internal/spec/a.md");
        assert_eq!(r[0].name, "a.md");
        assert_eq!(match_count(&r), 1, "the box's count is what matched");
        let none = rows(&es, Filter::All, "nope", &BTreeMap::new(), &folders, Some(&roots), None, true);
        assert!(none.is_empty());
        assert_eq!(SETTLE_MS, 150, "the list follows 150 ms after the last keystroke");
    }

    #[test]
    fn the_history_folder_is_folded_by_default_and_the_fold_is_remembered() {
        let es = vec![
            e("spec", "internal/spec/a.md", "final", "2026-12-01", "A", &[], ""),
            e("history", "internal/history/202612/t.md", "completed", "2026-12-02", "T", &[], "t"),
        ];
        let mut folders = BTreeMap::new();
        let mut tree = Folders::default();
        tree.open.insert(String::new());
        tree.open.insert("internal".to_string());
        tree.open.insert("internal/spec".to_string());
        folders.insert("knowledge".to_string(), tree);
        let roots = [root("knowledge", "", false), root("knowledge", "internal/history", true)];
        let history = Some(("knowledge", "internal/history"));
        let folded = rows(&es, Filter::All, "", &BTreeMap::new(), &folders, Some(&roots), history, true);
        assert!(visible_ids(&folded).contains(&"knowledge:internal/spec/a.md".to_string()));
        assert!(visible_ids(&folded).contains(&"knowledge:internal/history".to_string()), "the folder itself is a row");
        assert!(!visible_ids(&folded).contains(&"knowledge:internal/history/202612".to_string()), "the history folder is folded by default");
        let unfolded = rows(&es, Filter::All, "", &BTreeMap::new(), &folders, Some(&roots), history, false);
        assert!(visible_ids(&unfolded).contains(&"knowledge:internal/history/202612".to_string()), "unfolded, its own folders show");
        let found = rows(&es, Filter::All, "T", &BTreeMap::new(), &folders, Some(&roots), history, true);
        assert_eq!(visible_ids(&found), vec!["knowledge:internal/history/202612/t.md"], "a search shows a history match, folded or not");
    }

    #[test]
    fn a_knowledge_directory_inside_a_repository_is_the_root_and_the_code_around_it_is_not_drawn() {
        let es = vec![
            KnowledgeEntry { repo: "app".into(), ..e("design", "docs/design/a.md", "draft", "2026-12-01", "A", &[], "") },
            KnowledgeEntry { repo: "app".into(), ..e("spec", "docs/design/deep/b.md", "final", "2026-12-01", "B", &[], "") },
        ];
        let mut folders = BTreeMap::new();
        let mut tree = Folders::default();
        tree.open.insert(String::new());
        tree.open.insert("docs/design".to_string());
        tree.listings.insert(
            String::new(),
            vec![
                FileEntry { name: "src".into(), kind: "dir".into(), size: None, opaque: false, link: false },
                FileEntry { name: "docs".into(), kind: "dir".into(), size: None, opaque: false, link: false },
                FileEntry { name: "README.txt".into(), kind: "file".into(), size: Some(46), opaque: false, link: false },
            ],
        );
        tree.listings.insert(
            "docs/design".to_string(),
            vec![
                FileEntry { name: "a.md".into(), kind: "file".into(), size: Some(10), opaque: false, link: false },
                FileEntry { name: "deep".into(), kind: "dir".into(), size: None, opaque: false, link: false },
                FileEntry { name: "diagram.png".into(), kind: "file".into(), size: Some(2048), opaque: false, link: false },
            ],
        );
        folders.insert("app".to_string(), tree);
        let roots = [root("app", "docs/design", false)];
        let r = rows(&es, Filter::All, "", &BTreeMap::new(), &folders, Some(&roots), None, true);
        assert_eq!(
            visible_ids(&r),
            vec!["app:docs/design", "app:docs/design/deep", "app:docs/design/a.md", "app:docs/design/diagram.png"],
            "the tree is rooted at the declared knowledge directory; the repository's own folders and files are not rows"
        );
        assert_eq!(r[0].name, "docs/design", "the root row names the directory the knowledge lives in");
    }

    #[test]
    fn a_root_that_names_one_file_is_that_file_and_a_root_inside_another_is_its_folder() {
        let es = vec![
            KnowledgeEntry { repo: "app".into(), ..e("note", "notes/one.md", "final", "2026-12-01", "One", &[], "") },
            KnowledgeEntry { repo: "app".into(), ..e("spec", "docs/spec/a.md", "final", "2026-12-01", "A", &[], "") },
        ];
        let roots = [root("app", "notes/one.md", false), root("app", "docs", false), root("app", "docs/spec", false)];
        let mut folders = BTreeMap::new();
        let mut tree = Folders::default();
        tree.open.insert("docs".to_string());
        folders.insert("app".to_string(), tree);
        let r = rows(&es, Filter::All, "", &BTreeMap::new(), &folders, Some(&roots), None, true);
        assert_eq!(visible_ids(&r), vec!["app:docs", "app:docs/spec", "app:notes/one.md"], "a knowledge path that is one file is a file row, and a path inside another is that folder: {r:?}");
        assert!(!r[2].dir && r[2].entry.is_some(), "the file row carries the entry");
    }

    #[test]
    fn an_answer_that_names_no_roots_is_rooted_at_the_repository_as_an_older_control_plane_answers() {
        let es = vec![e("spec", "internal/spec/a.md", "final", "2026-12-01", "A", &[], "")];
        let r = rows(&es, Filter::All, "", &BTreeMap::new(), &BTreeMap::new(), None, None, true);
        assert_eq!(visible_ids(&r), vec!["knowledge:", "knowledge:internal"]);
    }

    #[test]
    fn a_listing_adds_the_files_that_are_not_knowledge_entries() {
        let es = vec![e("spec", "internal/spec/a.md", "final", "2026-12-01", "A", &[], "")];
        let mut folders = BTreeMap::new();
        let mut tree = Folders::default();
        tree.open.insert(String::new());
        tree.open.insert("internal".to_string());
        tree.open.insert("internal/spec".to_string());
        tree.listings.insert(
            "internal/spec".to_string(),
            vec![
                FileEntry { name: "a.md".into(), kind: "file".into(), size: Some(10), opaque: false, link: false },
                FileEntry { name: "diagram.png".into(), kind: "file".into(), size: Some(2048), opaque: false, link: false },
            ],
        );
        folders.insert("knowledge".to_string(), tree);
        let roots = [root("knowledge", "", false)];
        let r = rows(&es, Filter::All, "", &BTreeMap::new(), &folders, Some(&roots), None, true);
        let files: Vec<(&str, bool)> = r.iter().filter(|r| !r.dir).map(|r| (r.name.as_str(), r.entry.is_some())).collect();
        assert_eq!(files, vec![("a.md", true), ("diagram.png", false)], "a file the page cannot read as knowledge is still a row");
    }

    #[test]
    fn the_history_folder_is_the_one_the_project_declares() {
        let declared = Project { id: "p".into(), repo: "knowledge".into(), project: serde_json::json!({"history_as_knowledge": {"repo": "knowledge", "path": "internal/history"}}), ..Default::default() };
        assert_eq!(history_dir(&declared), Some(("knowledge".into(), "internal/history".into())));
        let unnamed = Project { id: "p".into(), repo: "knowledge".into(), project: serde_json::json!({"history_as_knowledge": {"repo": null, "path": "history"}}), ..Default::default() };
        assert_eq!(history_dir(&unnamed), Some(("knowledge".into(), "history".into())));
        let none = Project { id: "p".into(), repo: "knowledge".into(), project: serde_json::json!({}), ..Default::default() };
        assert_eq!(history_dir(&none), None);
    }

    #[test]
    fn marks_follow_the_status() {
        assert_eq!(mark(Category::Spec, "final"), Mark::Filled);
        assert_eq!(mark(Category::Design, "draft"), Mark::Hollow);
        assert_eq!(mark(Category::Design, "discussion"), Mark::Hollow);
        assert_eq!(mark(Category::Spec, "retired"), Mark::Struck);
        assert_eq!(mark(Category::Spec, "whatever"), Mark::Hollow);
        assert_eq!(mark(Category::History, "completed"), Mark::Filled);
        assert_eq!(mark(Category::History, "canceled"), Mark::Struck);
        assert_eq!(mark(Category::History, "final"), Mark::Hollow, "history goes by completed/canceled only");
    }

    #[test]
    fn filters_and_text_narrow_the_list() {
        let es = vec![
            e("spec", "specs/s.md", "final", "2026-12-01", "quickdev", &["workflow"], ""),
            e("constitution", "c.md", "final", "2026-12-01", "Rules", &[], ""),
            e("design", "design/x.md", "draft", "2026-11-01", "Front-end", &["design"], ""),
            e("contract", "k.md", "final", "2026-11-01", "Contract", &[], ""),
            e("history", "history/a.md", "completed", "2026-12-03", "A", &[], "261201-abcd"),
        ];
        let kept = |f: Filter, text: &str| -> Vec<String> { matches(&es, f, text, &BTreeMap::new()).iter().map(|e| e.path.clone()).collect() };
        assert_eq!(kept(Filter::Specs, ""), vec!["specs/s.md", "c.md"]);
        assert_eq!(kept(Filter::Design, ""), vec!["design/x.md", "k.md"]);
        assert_eq!(kept(Filter::History, ""), vec!["history/a.md"]);
        assert_eq!(kept(Filter::All, "").len(), 5);
        assert_eq!(kept(Filter::All, "front"), vec!["design/x.md"]);
        assert_eq!(kept(Filter::All, "workflow"), vec!["specs/s.md"]);
        assert_eq!(kept(Filter::All, "ABCD"), vec!["history/a.md"]);
        assert!(kept(Filter::All, "quick nope").is_empty());
        assert_eq!(kept(Filter::All, "   ").len(), 5, "blank keeps all");
        assert!(kept(Filter::Specs, "front").is_empty());
    }

    #[test]
    fn the_text_filter_reads_the_body_too() {
        let es = vec![
            e("spec", "specs/s.md", "final", "2026-12-01", "quickdev", &["workflow"], ""),
            e("design", "design/x.md", "draft", "2026-11-01", "Front-end", &[], ""),
            e("constitution", "c.md", "final", "2026-12-01", "Rules", &[], ""),
        ];
        let mut bodies = BTreeMap::new();
        // The bodies the search holds are lowercased once, when they were read.
        bodies.insert("knowledge:design/x.md".to_string(), "the reviewer reads the diff before the ruling.".to_string());
        let g = |text: &str| matches(&es, Filter::All, text, &bodies);
        // The word is in no title, tag, task or id: only the body holds it.
        assert_eq!(g("reviewer").len(), 1);
        assert_eq!(g("REVIEWER")[0].path, "design/x.md", "case does not matter");
        assert_eq!(g("ruling diff"), g("reviewer"), "several words must all be found");
        assert!(g("reviewer quickdev").is_empty(), "the words must all be in the one document");
        // Without the body read, the same search misses it.
        assert!(matches(&es, Filter::All, "reviewer", &BTreeMap::new()).is_empty());
        assert_eq!(g("").len(), 3, "an empty search keeps every document");
    }

    #[test]
    fn the_walk_over_the_rows_wraps() {
        let ids = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(moved_selection(&ids, None, 1), Some("a".to_string()));
        assert_eq!(moved_selection(&ids, Some("c"), 1), Some("a".to_string()), "wraps");
        assert_eq!(moved_selection(&ids, Some("nope"), -1), Some("a".to_string()));
        assert_eq!(moved_selection(&[], Some("x"), 1), None);
    }

    #[test]
    fn a_history_row_shows_its_title_and_its_task() {
        let a = e("history", "h.md", "completed", "2026-12-01", "Did it", &[], "261201-abcd");
        assert_eq!(row_title(&a), "Did it");
        assert_eq!(row_id(&a), "knowledge:h.md");
        let b = KnowledgeEntry { title: "  ".into(), ..a.clone() };
        assert_eq!(row_title(&b), "k");
    }

    #[test]
    fn the_body_leaves_the_front_matter_out() {
        let doc = "---\ntitle: T\ncategory: spec\n---\n\n# Heading\n\nText.\n";
        assert_eq!(body(doc), "# Heading\n\nText.\n");
        assert_eq!(body("---\ntitle: T\ncategory: spec\r\n---\r\n\r\nBody"), "Body");
        assert_eq!(body("# No front matter\n"), "# No front matter\n");
        assert_eq!(body("---\nunclosed: yes\n"), "---\nunclosed: yes\n", "an unclosed front matter is left as it is");
        assert_eq!(body(""), "");
        assert_eq!(body("---"), "---");
    }

    #[test]
    fn entries_parse_with_the_fields_the_server_sends() {
        let v: KnowledgeEntry = serde_json::from_str(r#"{"id":"specs","repo":"knowledge","path":"specs/quickdev.md","title":"quickdev","category":"spec","status":"draft","updated":"2026-12-01","tags":["a","b"],"task":"261201-x"}"#).unwrap();
        assert_eq!(v.task.as_deref(), Some("261201-x"));
        let v: KnowledgeEntry = serde_json::from_str(r#"{"id":"h","repo":"knowledge","path":"history/x.md","title":"x","category":"history","status":"completed","updated":"2026-12-01"}"#).unwrap();
        assert!(v.tags.is_empty() && v.task.is_none());
        let v: KnowledgeEntry = serde_json::from_str(r#"{"id":"h","repo":"knowledge","path":"history/x.md","title":"x","category":null,"status":null,"updated":null,"tags":[],"task":null}"#).unwrap();
        assert!(v.category.is_empty() && v.status.is_empty() && v.updated.is_empty() && v.task.is_none(), "a file without front matter is listed, not dropped");
    }
}
