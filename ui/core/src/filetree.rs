//! The Files tree of the right rail as plain functions over lazily loaded listings: the
//! rows on screen (repositories, open directories and their entries, depth included), the
//! natural order, the changed-only view, which directories still need loading, and the
//! keyboard steps. The window draws the rows these return.

use crate::model::{FileEntry, StatusEntry};
use crate::state::RepoFiles;
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// One row of the tree as drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub repo: String,
    /// The path relative to the repository; `""` is the repository row itself.
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub dir: bool,
    /// The row is expanded (a directory whose children follow).
    pub open: bool,
    /// A directory that could be listed (not known to be empty, not opaque).
    pub expandable: bool,
    /// The marker letter of a changed path (M, A, D, R, ?), when it is changed.
    pub status: Option<char>,
    /// The row is a symbolic link (the project root's `AGENTS.md` and `sandbar.project`).
    pub link: bool,
    /// A directory on the path to a changed file: the view tints its name so the badge
    /// can be followed down. Files, repository rows and the project root's own rows are
    /// never tinted.
    pub tinted: bool,
}

impl TreeRow {
    pub fn is_repo(&self) -> bool {
        self.path.is_empty()
    }
}

/// The changed paths of a repository: path → marker letter. The two-letter porcelain status
/// (` M`, `MM`, `??`) shows as its first letter.
pub fn changed_map(status: Option<&crate::model::RepoStatus>) -> BTreeMap<String, char> {
    status.map(|s| s.entries.iter().filter_map(|StatusEntry { path, status }| status.trim().chars().next().map(|c| (path.clone(), c))).collect()).unwrap_or_default()
}

/// A key that sorts names the way people expect: runs of digits compare as numbers, so
/// `file9` comes before `file10`; letters compare without case, ties by the raw text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    Num(u64),
    Text(String),
}

pub fn natural_key(s: &str) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut digits = String::new();
    let flush_text = |out: &mut Vec<Chunk>, text: &mut String| {
        if !text.is_empty() {
            out.push(Chunk::Text(std::mem::take(text).to_lowercase()));
        }
    };
    let flush_digits = |out: &mut Vec<Chunk>, digits: &mut String| {
        if !digits.is_empty() {
            out.push(Chunk::Num(digits.parse().unwrap_or(u64::MAX)));
            digits.clear();
        }
    };
    for c in s.chars() {
        if c.is_ascii_digit() {
            flush_text(&mut out, &mut text);
            digits.push(c);
        } else {
            flush_digits(&mut out, &mut digits);
            text.push(c);
        }
    }
    flush_text(&mut out, &mut text);
    flush_digits(&mut out, &mut digits);
    out
}

pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (ka, kb) = (natural_key(a), natural_key(b));
    for (x, y) in ka.iter().zip(kb.iter()) {
        let ord = match (x, y) {
            (Chunk::Num(m), Chunk::Num(n)) => m.cmp(n),
            (Chunk::Text(x), Chunk::Text(y)) => x.cmp(y),
            (Chunk::Num(_), Chunk::Text(_)) | (Chunk::Text(_), Chunk::Num(_)) => a.to_lowercase().cmp(&b.to_lowercase()),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    ka.len().cmp(&kb.len()).then_with(|| a.cmp(b))
}

/// Directories first, then files; each in natural order.
pub fn sort_entries(entries: &mut [FileEntry]) {
    entries.sort_by(|a, b| (b.kind == "dir").cmp(&(a.kind == "dir")).then_with(|| natural_cmp(&a.name, &b.name)));
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// Whether a changed path lies inside a directory.
fn contains_changed(dir: &str, changed: &BTreeMap<String, char>) -> bool {
    if dir.is_empty() {
        return !changed.is_empty();
    }
    let prefix = format!("{dir}/");
    changed.keys().any(|p| p.starts_with(&prefix))
}

/// The rows of one repository: the repository row, then its entries, each open directory
/// followed by its children at the next depth. A directory whose listing has not arrived
/// shows as a row with nothing under it. With `changed_only`, only changed files show, with
/// their parent directories, and those parents are always expanded (the toggle is not
/// theirs to open in that view); directories that contain no change are left out.
pub fn flatten(repo: &str, rf: &RepoFiles, changed_only: bool) -> Vec<TreeRow> {
    let changed = changed_map(rf.status.as_ref());
    let open = if changed_only { !changed.is_empty() } else { rf.open.contains("") };
    let mut out = vec![TreeRow { repo: repo.to_owned(), path: String::new(), name: repo.to_owned(), depth: 0, dir: true, open, expandable: true, status: None, link: false, tinted: false }];
    if !open {
        return out;
    }
    walk(repo, rf, "", 1, &changed, changed_only, &mut out);
    out
}

fn walk(repo: &str, rf: &RepoFiles, dir: &str, depth: usize, changed: &BTreeMap<String, char>, changed_only: bool, out: &mut Vec<TreeRow>) {
    let Some(list) = rf.listings.get(dir) else { return };
    let mut entries: Vec<FileEntry> = list.clone();
    sort_entries(&mut entries);
    for e in entries {
        // The repository's own git directory and the task runs are not something a person
        // opens here.
        if e.kind == "dir" && (e.name == ".git" || e.name == ".sandbar") {
            continue;
        }
        let full = join(dir, &e.name);
        if e.kind == "dir" {
            let inside = contains_changed(&full, changed);
            let listing = rf.listings.get(&full);
            if changed_only && !inside {
                continue;
            }
            let opaque = e.opaque;
            let expandable = !opaque && !listing.is_some_and(|l| l.is_empty());
            let open = if changed_only { inside && !opaque } else { rf.open.contains(&full) };
            out.push(TreeRow { repo: repo.to_owned(), path: full.clone(), name: e.name.clone(), depth, dir: true, open, expandable, status: changed.get(&full).copied(), link: false, tinted: inside });
            if open && !opaque {
                walk(repo, rf, &full, depth + 1, changed, changed_only, out);
            }
        } else {
            let status = changed.get(&full).copied();
            if changed_only && status.is_none() {
                continue;
            }
            out.push(TreeRow { repo: repo.to_owned(), path: full, name: e.name, depth, dir: false, open: false, expandable: false, status, link: e.link, tinted: false });
        }
    }
}

/// The rows of the whole tree: the project root's own entries first (files and links,
/// links first, then the other directories that are not repositories), then each
/// repository group in declaration order. The root's files carry no change marker: they
/// live outside every repository.
pub fn assembled(root: Option<&RepoFiles>, repos: &[String], files: &BTreeMap<String, RepoFiles>, changed_only: bool) -> Vec<TreeRow> {
    let mut out = Vec::new();
    if let Some(root) = root {
        root_rows(root, repos, &mut out);
    }
    for r in repos {
        match files.get(r) {
            Some(rf) => out.extend(flatten(r, rf, changed_only)),
            None => out.push(TreeRow { repo: r.clone(), path: String::new(), name: r.clone(), depth: 0, dir: true, open: false, expandable: true, status: None, link: false, tinted: false }),
        }
    }
    out
}

/// The alias for a caller that keeps the project root under the empty repository id.
pub fn all_rows(repos: &[String], files: &BTreeMap<String, RepoFiles>, changed_only: bool) -> Vec<TreeRow> {
    assembled(files.get(""), repos, files, changed_only)
}

/// The project root's rows: its files and links (links first, then names in natural order),
/// then any directory that is not a declared repository, each open one followed by its
/// children. A declared repository is left for `flatten`, which knows its status.
fn root_rows(rf: &RepoFiles, repos: &[String], out: &mut Vec<TreeRow>) {
    let Some(list) = rf.listings.get("") else { return };
    let mut leaves: Vec<FileEntry> = Vec::new();
    let mut dirs: Vec<FileEntry> = Vec::new();
    for e in list {
        if e.name == ".git" || e.name == ".sandbar" {
            continue;
        }
        if e.kind == "dir" {
            if repos.iter().any(|r| *r == e.name) {
                continue;
            }
            dirs.push(e.clone());
        } else {
            leaves.push(e.clone());
        }
    }
    leaves.sort_by(|a, b| b.link.cmp(&a.link).then_with(|| natural_cmp(&a.name, &b.name)));
    dirs.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    for e in leaves {
        out.push(TreeRow { repo: String::new(), path: e.name.clone(), name: e.name, depth: 0, dir: false, open: false, expandable: false, status: None, link: e.link, tinted: false });
    }
    let no_changes = BTreeMap::new();
    for e in dirs {
        let full = e.name.clone();
        let listing = rf.listings.get(&full);
        let expandable = !e.opaque && !listing.is_some_and(|l| l.is_empty());
        let open = rf.open.contains(&full);
        out.push(TreeRow { repo: String::new(), path: full.clone(), name: e.name.clone(), depth: 0, dir: true, open, expandable, status: None, link: e.link, tinted: false });
        if open && !e.opaque {
            walk("", rf, &full, 1, &no_changes, false, out);
        }
    }
}

/// The directory paths whose listing the changed-only view still needs: every parent of a
/// changed path that has no listing and no recorded error yet. The root counts only when
/// it has not been listed.
pub fn missing_dirs(rf: &RepoFiles) -> Vec<String> {
    let mut need: Vec<String> = Vec::new();
    let has = |p: &String| rf.listings.contains_key(p) || rf.errors.contains_key(p);
    if !has(&String::new()) {
        need.push(String::new());
    }
    for p in changed_map(rf.status.as_ref()).keys() {
        let mut rest = p.as_str();
        while let Some((head, _)) = rest.rsplit_once('/') {
            rest = head;
            if !has(&rest.to_owned()) && !need.iter().any(|n| n == rest) {
                need.push(rest.to_owned());
            }
        }
    }
    // Parents before children: a listing of a child only helps once its parent is a row.
    need.sort_by_key(|p| p.matches('/').count());
    need
}

/// A keyboard step over the flattened rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Right,
    Left,
}

/// What one key does to the selection: the row to select and, for Right and Left, the
/// directory to toggle (if any). On the repository row, Left and Right toggle it too.
pub fn key_step(rows: &[TreeRow], current: Option<(&str, &str)>, key: Key) -> (Option<(String, String)>, Option<String>) {
    if rows.is_empty() {
        return (None, None);
    }
    let pos = current.and_then(|(r, p)| rows.iter().position(|x| x.repo == r && x.path == p));
    let select = |row: Option<&TreeRow>| row.map(|r| (r.repo.clone(), r.path.clone()));
    match key {
        Key::Up | Key::Down => {
            let step = if key == Key::Down { 1isize } else { -1 };
            let i = match pos {
                Some(i) => (i as isize + step).rem_euclid(rows.len() as isize) as usize,
                None if step > 0 => 0,
                None => rows.len() - 1,
            };
            (select(rows.get(i)), None)
        }
        Key::Right => match pos.and_then(|i| rows.get(i)) {
            Some(row) if row.dir && !row.open && row.expandable => (select(Some(row)), Some(row.path.clone())),
            other => (select(other), None),
        },
        Key::Left => match pos.and_then(|i| rows.get(i)) {
            Some(row) if row.dir && row.open => (select(Some(row)), Some(row.path.clone())),
            // A root-row's parent is not drawn (the root itself is the top level): it stays.
            Some(row) if !row.is_repo() && !row.repo.is_empty() => (select(parent(rows, row)), None),
            other => (select(other), None),
        },
    }
}

fn parent<'a>(rows: &'a [TreeRow], row: &TreeRow) -> Option<&'a TreeRow> {
    let up = row.path.rsplit_once('/').map(|(h, _)| h.to_owned()).unwrap_or_default();
    rows.iter().find(|x| x.repo == row.repo && x.path == up && x.depth < row.depth)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RepoStatus;

    fn e(name: &str, dir: bool) -> FileEntry {
        FileEntry { name: name.to_owned(), kind: if dir { "dir".into() } else { "file".into() }, size: None, opaque: false, link: false }
    }

    fn l(name: &str) -> FileEntry {
        FileEntry { name: name.to_owned(), kind: "file".into(), size: None, opaque: false, link: true }
    }

    fn status(entries: &[(&str, &str)]) -> RepoStatus {
        RepoStatus { branch: Some("main".into()), ahead: 0, behind: 0, entries: entries.iter().map(|(p, s)| StatusEntry { path: p.to_string(), status: s.to_string() }).collect() }
    }

    fn rf(listings: &[(&str, Vec<FileEntry>)], open: &[&str], status: Option<RepoStatus>) -> RepoFiles {
        RepoFiles { status, status_error: None, listings: listings.iter().map(|(p, l)| ((*p).to_string(), l.clone())).collect::<BTreeMap<String, Vec<FileEntry>>>(), open: open.iter().map(|s| s.to_string()).collect(), errors: Default::default() }
    }

    fn shape(rows: &[TreeRow]) -> Vec<(&str, usize, bool)> {
        rows.iter().map(|r| (r.path.as_str(), r.depth, r.open)).collect()
    }

    #[test]
    fn natural_sort_puts_numbers_in_order_and_folders_first() {
        assert_eq!(natural_cmp("file9", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("file10", "file9"), Ordering::Greater);
        assert_eq!(natural_cmp("v2", "v10"), Ordering::Less);
        assert_eq!(natural_cmp("B", "a"), Ordering::Greater, "case-insensitive, so a before B");
        assert_eq!(natural_cmp("A", "a"), Ordering::Less, "tie: raw text");
        assert_eq!(natural_cmp("x1y", "x1"), Ordering::Greater);
        assert_eq!(natural_cmp("2", "10"), Ordering::Less);
        let mut es = vec![e("z.rs", false), e("10-x", true), e("b2", true), e("a", false), e("b10", true), e(".git", true)];
        sort_entries(&mut es);
        let names: Vec<&str> = es.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, vec![".git", "10-x", "b2", "b10", "a", "z.rs"]);
    }

    #[test]
    fn flatten_follows_the_open_directories_with_depth() {
        let files = rf(&[("", vec![e("src", true), e("README.md", false)]), ("src", vec![e("deep", true), e("main.rs", false)]), ("src/deep", vec![e("x.rs", false)])], &["", "src"], Some(status(&[("src/deep/x.rs", " M"), ("README.md", "A")])));
        let rows = flatten("app", &files, false);
        assert_eq!(shape(&rows), vec![("", 0, true), ("src", 1, true), ("src/deep", 2, false), ("src/main.rs", 2, false), ("README.md", 1, false)]);
        assert_eq!(rows[4].status, Some('A'));
        assert!(rows[1].expandable && rows[1].status.is_none());
        let files2 = RepoFiles { open: ["".to_owned(), "src".to_owned(), "src/deep".to_owned()].into_iter().collect(), ..files.clone() };
        let rows = flatten("app", &files2, false);
        assert_eq!(shape(&rows), vec![("", 0, true), ("src", 1, true), ("src/deep", 2, true), ("src/deep/x.rs", 3, false), ("src/main.rs", 2, false), ("README.md", 1, false)]);
        assert_eq!(rows[3].status, Some('M'));
        let closed = RepoFiles { open: Default::default(), ..files.clone() };
        assert_eq!(shape(&flatten("app", &closed, false)), vec![("", 0, false)], "a closed repository shows its row only");
        let unloaded = RepoFiles { listings: [(String::new(), vec![e("src", true)])].into_iter().collect(), open: ["".to_owned(), "src".to_owned()].into_iter().collect(), ..Default::default() };
        let rows = flatten("app", &unloaded, false);
        assert_eq!(shape(&rows), vec![("", 0, true), ("src", 1, true)], "a directory whose listing has not arrived still has a row");
        assert!(rows[1].expandable);
    }

    #[test]
    fn the_git_directory_is_left_out() {
        // The control plane lists `.git` at a repository's root (the dev plane does).
        let files = rf(&[("", vec![e(".git", true), e("src", true), e(".gitignore", false)])], &[""], None);
        assert_eq!(shape(&flatten("app", &files, false)), vec![("", 0, true), ("src", 1, false), (".gitignore", 1, false)]);
    }

    #[test]
    fn changed_only_shows_changed_files_and_their_parents_open() {
        let files = rf(&[("", vec![e("src", true), e("README.md", false), e("docs", true)]), ("src", vec![e("deep", true), e("main.rs", false)]), ("src/deep", vec![e("x.rs", false)]), ("docs", vec![e("y.md", false)])], &[""], Some(status(&[("src/deep/x.rs", " M"), ("README.md", "??")])));
        let rows = flatten("app", &files, true);
        assert_eq!(shape(&rows), vec![("", 0, true), ("src", 1, true), ("src/deep", 2, true), ("src/deep/x.rs", 3, false), ("README.md", 1, false)], "the parents of a change are open even though nobody opened them; docs has no change");
        assert_eq!(rows.iter().map(|r| r.status).collect::<Vec<_>>(), vec![None, None, None, Some('M'), Some('?')]);
        assert_eq!(shape(&flatten("app", &files, false)), vec![("", 0, true), ("docs", 1, false), ("src", 1, false), ("README.md", 1, false)]);
        let none = RepoFiles { status: None, ..files.clone() };
        assert_eq!(shape(&flatten("app", &none, true)), vec![("", 0, false)], "no status: nothing to show but the row, folded");
    }

    #[test]
    fn the_folder_on_the_path_to_a_change_is_tinted_and_a_folder_without_one_is_not() {
        let files = rf(
            &[("", vec![e("src", true), e("docs", true), e("README.md", false)]), ("src", vec![e("deep", true)]), ("docs", vec![e("y.md", false)])],
            &["", "src", "docs"],
            Some(status(&[("src/deep/x.rs", " M")])),
        );
        let rows = flatten("app", &files, false);
        let tinted = |p: &str| rows.iter().find(|r| r.path == p).map(|r| r.tinted);
        assert_eq!(tinted("src"), Some(true), "a folder holding a change is tinted");
        assert_eq!(tinted("src/deep"), Some(true), "so is every folder below it on the path");
        assert_eq!(tinted("docs"), Some(false), "a folder without a change is not");
        assert_eq!(tinted("README.md"), Some(false), "nor is a file");
        assert_eq!(tinted(""), Some(false), "the repository row carries the badge, not a tint");
        assert!(rows.iter().filter(|r| r.tinted).all(|r| r.dir), "only folders are tinted");
        // The same holds under the changed-only view.
        let rows = flatten("app", &files, true);
        assert!(rows.iter().find(|r| r.path == "src").is_some_and(|r| r.tinted));
        assert!(rows.iter().find(|r| r.path == "docs").is_none(), "a folder without a change is left out");
        let none = RepoFiles { status: None, ..files.clone() };
        assert!(flatten("app", &none, false).iter().all(|r| !r.tinted), "no status: nothing is tinted");
    }

    #[test]
    fn the_assembled_tree_puts_the_root_entries_first_then_the_repositories() {
        let root = rf(
            &[("", vec![e("app", true), e("knowledge", true), e("sandbar-sdk", true), e("README.md", false), e("AGENTS.md", false), e("sandbar.project", false), e("REPORT.md", false), e(".sandbar", true)])],
            &[""],
            None,
        );
        let mut root = root;
        root.listings.get_mut("").unwrap()[4] = l("AGENTS.md");
        root.listings.get_mut("").unwrap()[5] = l("sandbar.project");
        let app = rf(&[("", vec![e("src", true), e("README.md", false)]), ("src", vec![e("main.rs", false)])], &["", "src"], Some(status(&[("src/main.rs", " M"), ("README.md", "A")])));
        let know = rf(&[("", vec![e("design", true)])], &[""], Some(status(&[])));
        let files: BTreeMap<String, RepoFiles> = [("app".to_owned(), app), ("knowledge".to_owned(), know)].into_iter().collect();
        let rows = assembled(Some(&root), &["app".to_owned(), "knowledge".to_owned()], &files, false);
        let seen: Vec<(&str, &str, usize, bool, bool, Option<char>, bool)> = rows.iter().map(|r| (r.repo.as_str(), r.path.as_str(), r.depth, r.dir, r.open, r.status, r.link)).collect();
        assert_eq!(
            seen,
            vec![
                ("", "AGENTS.md", 0, false, false, None, true),
                ("", "sandbar.project", 0, false, false, None, true),
                ("", "README.md", 0, false, false, None, false),
                ("", "REPORT.md", 0, false, false, None, false),
                ("", "sandbar-sdk", 0, true, false, None, false),
                ("app", "", 0, true, true, None, false),
                ("app", "src", 1, true, true, None, false),
                ("app", "src/main.rs", 2, false, false, Some('M'), false),
                ("app", "README.md", 1, false, false, Some('A'), false),
                ("knowledge", "", 0, true, true, None, false),
                ("knowledge", "design", 1, true, false, None, false),
            ],
            "links first at the root, then the other root files, then a directory that is not a repository, then the repositories"
        );
        assert_eq!(rows[0].name, "AGENTS.md");
        assert_eq!(rows[1].name, "sandbar.project");
        assert!(rows[0].link && rows[1].link);
        assert!(rows.iter().filter(|r| r.repo.is_empty() && !r.dir).all(|r| r.status.is_none()), "the root's own files carry no marker");
        assert!(rows.iter().filter(|r| r.repo == "app").any(|r| r.status == Some('M')));
    }

    #[test]
    fn a_root_directory_that_is_not_a_repository_opens_and_remembers_it() {
        let mut root = rf(&[("", vec![e("sandbar-sdk", true), e("README.md", false)]), ("sandbar-sdk", vec![e("notes.md", false)])], &["", "sandbar-sdk"], None);
        root.listings.get_mut("").unwrap()[0].opaque = false;
        let files: BTreeMap<String, RepoFiles> = BTreeMap::new();
        let rows = assembled(Some(&root), &[], &files, false);
        assert_eq!(shape(&rows), vec![("README.md", 0, false), ("sandbar-sdk", 0, true), ("sandbar-sdk/notes.md", 1, false)]);
        assert!(rows[1].expandable);
        assert!(rows.iter().all(|r| r.status.is_none()));
    }

    #[test]
    fn a_tree_without_a_root_listing_is_the_repositories_as_before() {
        let app = rf(&[("", vec![e("README.md", false)])], &[""], None);
        let files: BTreeMap<String, RepoFiles> = [("app".to_owned(), app)].into_iter().collect();
        assert_eq!(shape(&assembled(None, &["app".to_owned()], &files, false)), vec![("", 0, true), ("README.md", 1, false)]);
    }

    #[test]
    fn missing_dirs_lists_the_unloaded_parents_of_changes() {
        let files = rf(&[("", vec![e("src", true)])], &[""], Some(status(&[("src/deep/x.rs", "M"), ("src/a.rs", "M")])));
        assert_eq!(missing_dirs(&files), vec!["src", "src/deep"], "parents before children");
        let mut loaded = files.clone();
        loaded.listings.insert("src".into(), vec![e("deep", true), e("a.rs", false)]);
        assert_eq!(missing_dirs(&loaded), vec!["src/deep"]);
        loaded.errors.insert("src/deep".into(), "boom".into());
        assert_eq!(missing_dirs(&loaded), Vec::<String>::new(), "a failed listing is not asked again");
        assert_eq!(missing_dirs(&RepoFiles::default()), vec![""], "the root itself");
    }

    #[test]
    fn the_keyboard_walks_expands_folds_and_goes_up() {
        let files = rf(&[("", vec![e("src", true), e("README.md", false)]), ("src", vec![e("deep", true), e("main.rs", false)]), ("src/deep", vec![e("x.rs", false)])], &["", "src", "src/deep"], None);
        let rows = flatten("app", &files, false);
        assert_eq!(rows.len(), 6, "repo, src, deep, x.rs, main.rs, README");
        assert_eq!(shape(&rows), vec![("", 0, true), ("src", 1, true), ("src/deep", 2, true), ("src/deep/x.rs", 3, false), ("src/main.rs", 2, false), ("README.md", 1, false)]);
        let cur = Some(("app", "src/deep/x.rs"));
        assert_eq!(key_step(&rows, None, Key::Down), (Some(("app".into(), "".into())), None), "nothing selected: Down takes the first row");
        assert_eq!(key_step(&rows, None, Key::Up), (Some(("app".into(), "README.md".into())), None), "nothing selected: Up takes the last row");
        assert_eq!(key_step(&rows, cur, Key::Up), (Some(("app".into(), "src/deep".into())), None));
        assert_eq!(key_step(&rows, cur, Key::Left), (Some(("app".into(), "src/deep".into())), None), "a file goes to its parent");
        assert_eq!(key_step(&rows, cur, Key::Right), (cur.map(|(a, b)| (a.to_owned(), b.to_owned())), None), "Right on a file does nothing");
        assert_eq!(key_step(&rows, Some(("app", "src/deep")), Key::Left), (Some(("app".into(), "src/deep".into())), Some("src/deep".into())), "an open directory folds");
        assert_eq!(key_step(&rows, Some(("app", "src")), Key::Left), (Some(("app".into(), "src".into())), Some("src".into())));
        let closed = RepoFiles { open: ["".to_owned()].into_iter().collect(), ..files.clone() };
        let rows = flatten("app", &closed, false);
        assert_eq!(key_step(&rows, Some(("app", "src")), Key::Right), (Some(("app".into(), "src".into())), Some("src".into())), "a closed directory expands");
        assert_eq!(key_step(&rows, Some(("app", "src")), Key::Left), (Some(("app".into(), "".into())), None), "a closed directory goes to the repository row");
        assert_eq!(key_step(&rows, Some(("app", "README.md")), Key::Left), (Some(("app".into(), "".into())), None));
        assert_eq!(key_step(&rows, Some(("app", "")), Key::Left), (Some(("app".into(), "".into())), Some("".into())), "the repository row folds and expands too");
        assert_eq!(key_step(&[], Some(("app", "")), Key::Down), (None, None));
    }

    #[test]
    fn the_marker_letter_is_the_first_of_the_porcelain_status() {
        let m = changed_map(Some(&status(&[("a", " M"), ("b", "MM"), ("c", "??"), ("d", "A "), ("e", "R ")])));
        assert_eq!(m.values().copied().collect::<Vec<_>>(), vec!['M', 'M', '?', 'A', 'R']);
        assert!(changed_map(None).is_empty());
    }
}
