//! Read-only file access for the front-end's Files pane: list a directory, serve a file,
//! parse `git status`. Paths are confined to the repository's checkout (`..` and symlink
//! escapes are refused by name); `.git`, `node_modules` and `target` are listed but never
//! descended into; large and binary files are refused by name, never served half-way.
#![allow(unreachable_pub)]
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

/// The largest file served: 1 MiB.
pub const MAX_FILE_BYTES: u64 = 1 << 20;
/// A file with a NUL byte in its first 64 KiB is binary.
pub const BINARY_SNIFF_BYTES: usize = 64 << 10;
/// Directory names listed as opaque (never descended into).
pub const OPAQUE_DIRS: &[&str] = &[".git", ".sandbar", "node_modules", "target"];

/// Whether a path has a `.sandbar` component: the task runs' own directory is never served
/// as a file or listed as a directory.
pub fn under_sandbar(path: &str) -> bool {
    Path::new(path).components().any(|c| c.as_os_str() == ".sandbar")
}

/// Whether `full` (already confined under `root`) resolves into the root's `.sandbar/`.
/// The lexical check above catches the ordinary paths; this catches a link that leads there.
pub fn resolves_under_sandbar(root: &Path, full: &Path) -> bool {
    full.strip_prefix(root).ok().is_some_and(|rel| under_sandbar(&rel.to_string_lossy()))
}

/// Resolve `path` (relative or absolute, inside `root`) and confine it to `root`: every
/// component of the canonicalized path must lie under the canonical root. Symlinks that
/// leave the tree, `..`, and absolute paths elsewhere are refused with a reason naming
/// what was asked. A path that does not exist is allowed (the caller reports it): only
/// confinement is decided here, on the parent that exists.
pub fn confine(root: &Path, path: &str) -> Result<PathBuf, String> {
    confine_named(root, path, "repository")
}

/// `confine`, saying what the tree is in the refusals: a repository, or the project root.
pub fn confine_named(root: &Path, path: &str, noun: &str) -> Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|e| format!("the {noun} {} does not exist: {e}", root.display()))?;
    let asked = Path::new(path);
    let joined = if asked.is_absolute() { asked.to_path_buf() } else { root.join(asked) };
    // Clean without touching the filesystem first: `..` must not climb out even before
    // canonicalization (which would resolve it).
    let mut clean = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !clean.pop() {
                    return Err(format!("path {path:?} climbs above the {noun}"));
                }
            }
            other => clean.push(other.as_os_str()),
        }
    }
    // The lexically cleaned path must already be inside the root (before any symlink is
    // followed): `..` is refused even when a link would lead back in.
    let clean = if clean.is_absolute() { clean } else { root.join(clean) };
    if !(clean == root || clean.starts_with(&root)) {
        return Err(format!("path {path:?} climbs outside the {noun}"));
    }
    // Now resolve symlinks on the part that exists: canonicalize the deepest existing
    // ancestor and check it is inside the root.
    let mut existing = clean.clone();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        match (existing.file_name(), existing.parent()) {
            (Some(n), Some(p)) => {
                rest.push(n.to_owned());
                existing = p.to_path_buf();
            }
            _ => break,
        }
    }
    let canon = existing.canonicalize().map_err(|e| format!("cannot resolve {path:?}: {e}"))?;
    let mut full = canon;
    for r in rest.iter().rev() {
        full.push(r);
    }
    if !(full == root || full.starts_with(&root)) {
        return Err(format!("path {path:?} resolves outside the {noun} (to {})", full.display()));
    }
    Ok(full)
}

/// One entry of a directory listing.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub kind: &'static str,
    pub size: Option<u64>,
    pub opaque: bool,
    /// The entry is a symbolic link. It is still listed as what it points at, so the file
    /// endpoint can open it; the front-end only marks it as a link.
    pub link: bool,
}

impl Entry {
    pub fn to_value(&self) -> Value {
        let mut v = json!({ "name": self.name, "kind": self.kind });
        if let Some(s) = self.size {
            v["size"] = json!(s);
        }
        if self.opaque {
            v["opaque"] = json!(true);
        }
        if self.link {
            v["link"] = json!(true);
        }
        v
    }
}

/// List a directory: dirs first, then files, each alphabetical; `.git`, `node_modules` and
/// `target` as opaque dirs. Symlinks are listed by their own kind (a symlink to a file is a
/// file) without being followed out of the tree by the `file` endpoint, which confines.
pub fn list(dir: &Path) -> std::io::Result<Vec<Entry>> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let own = e.path().symlink_metadata()?;
        let link = own.file_type().is_symlink();
        let md = if link { std::fs::metadata(e.path()).unwrap_or(own) } else { own };
        if md.is_dir() {
            let opaque = OPAQUE_DIRS.contains(&name.as_str());
            dirs.push(Entry { name, kind: "dir", size: None, opaque, link });
        } else {
            files.push(Entry { name, kind: "file", size: Some(md.len()), opaque: false, link });
        }
    }
    dirs.sort_by(|a, b| a.name.cmp(&b.name));
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(dirs.into_iter().chain(files).collect())
}

/// Binary by the NUL-byte rule: a NUL in the first 64 KiB.
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(BINARY_SNIFF_BYTES).any(|b| *b == 0)
}

/// A guessed content type from the extension; `application/octet-stream` for the unknown.
pub fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "md" => "text/markdown; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "toml" | "rs" | "py" | "sh" | "js" | "mjs" | "ts" | "json" | "yaml" | "yml" | "html" | "css" | "c" | "h" | "cpp" | "hpp" | "go" | "java" | "kt" | "rb" | "sql" | "xml" | "csv" | "lock" | "log" | "ini" | "cfg" | "conf" => {
            if path.extension().and_then(|e| e.to_str()) == Some("json") { "application/json; charset=utf-8" } else { "text/plain; charset=utf-8" }
        }
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// `git status --porcelain --branch`, parsed: the entries (`path`, two-letter `status`
/// with a space for "none"), the branch, and ahead/behind when the upstream is known.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StatusEntry {
    pub path: String,
    pub status: String,
}

/// `git status --porcelain --branch`, parsed: the entries, the branch, and ahead/behind
/// when the upstream is known.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Status {
    pub branch: Option<String>,
    pub ahead: u64,
    pub behind: u64,
    pub entries: Vec<StatusEntry>,
}

pub fn parse_status(text: &str) -> Status {
    let mut st = Status::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            // `## main...origin/main [ahead 1, behind 2]` or `## main` or `## HEAD (no branch)`
            let (head, tracking) = match rest.split_once("...") {
                Some((h, t)) => (h, Some(t)),
                None => (rest, None),
            };
            st.branch = Some(head.trim().to_owned());
            if let Some(t) = tracking {
                if let Some(b) = t.split_once('[').map(|(_, b)| b.trim_end_matches(']')) {
                    for part in b.split(',') {
                        let mut it = part.trim().split_whitespace();
                        match (it.next(), it.next()) {
                            (Some("ahead"), Some(n)) => st.ahead = n.parse().unwrap_or(0),
                            (Some("behind"), Some(n)) => st.behind = n.parse().unwrap_or(0),
                            _ => {}
                        }
                    }
                }
            }
            continue;
        }
        if line.len() < 3 {
            continue;
        }
        // Renames: `R  old -> new`; the entry is the new path.
        let xy = &line[..2];
        let mut path = line[3..].trim().to_owned();
        if xy.starts_with('R') || xy.starts_with('C') {
            if let Some((_, new)) = path.rsplit_once(" -> ") {
                path = new.to_owned();
            }
        }
        let status = xy.trim().to_owned();
        st.entries.push(StatusEntry { path, status });
    }
    st
}

impl Status {
    pub fn to_value(&self) -> Value {
        json!({
            "branch": self.branch,
            "ahead": self.ahead,
            "behind": self.behind,
            "entries": self.entries.iter().map(|e| json!({ "path": e.path, "status": e.status })).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> PathBuf {
        let d = crate::test_dir("files-test");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::write(d.join("calc.py"), "print(1)\n").unwrap();
        std::fs::write(d.join("src/deep/a.rs"), "fn main() {}\n").unwrap();
        std::fs::write(d.join("blob.bin"), b"abc\0def").unwrap();
        std::fs::write(d.join("big.txt"), "x".repeat((MAX_FILE_BYTES + 1) as usize)).unwrap();
        std::fs::write(d.join("note.md"), "hi\n").unwrap();
        std::os::unix::fs::symlink("note.md", d.join("alias.md")).unwrap();
        std::fs::create_dir_all(d.join(".sandbar/runs")).unwrap();
        d
    }

    #[test]
    fn paths_stay_inside_the_repository() {
        let d = tree();
        let d = d.canonicalize().unwrap();
        assert_eq!(confine(&d, "calc.py").unwrap(), d.join("calc.py"));
        assert_eq!(confine(&d, "src/deep/../deep/a.rs").unwrap(), d.join("src/deep/a.rs"));
        assert!(confine(&d, "../sandbar.project").is_err(), ".. out of the tree is refused");
        assert!(confine(&d, "src/../../x").is_err());
        assert!(confine(&d, "/etc/passwd").is_err(), "an absolute path elsewhere is refused");
        assert!(confine(&d, "missing/file.txt").is_ok(), "a missing path is the caller's to report (confinement only)");
        // A symlink pointing out of the tree: listed, but confined away.
        std::os::unix::fs::symlink("/etc", d.join("etc-link")).unwrap();
        let e = confine(&d, "etc-link/passwd").unwrap_err();
        assert!(e.contains("outside the repository"), "{e}");
        // A symlink INSIDE the tree is fine.
        std::os::unix::fs::symlink("calc.py", d.join("alias.py")).unwrap();
        assert_eq!(confine(&d, "alias.py").unwrap(), d.join("calc.py"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn listing_puts_dirs_first_and_marks_opaque_ones() {
        let d = tree();
        let l = list(&d).unwrap();
        let names: Vec<&str> = l.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, [".git", ".sandbar", "node_modules", "src", "alias.md", "big.txt", "blob.bin", "calc.py", "note.md"]);
        assert!(l.iter().find(|e| e.name == ".git").unwrap().opaque);
        assert!(l.iter().find(|e| e.name == ".sandbar").unwrap().opaque);
        assert!(l.iter().find(|e| e.name == "node_modules").unwrap().opaque);
        assert!(!l.iter().find(|e| e.name == "src").unwrap().opaque);
        assert_eq!(l.iter().find(|e| e.name == "calc.py").unwrap().to_value(), json!({"name": "calc.py", "kind": "file", "size": 9}));
        assert_eq!(l.iter().find(|e| e.name == "alias.md").unwrap().to_value(), json!({"name": "alias.md", "kind": "file", "size": 3, "link": true}));
        assert!(!l.iter().find(|e| e.name == "note.md").unwrap().link);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_sandbar_directory_is_never_served() {
        for p in [".sandbar", ".sandbar/runs", "a/.sandbar/b", "./.sandbar", "a/../.sandbar/x"] {
            assert!(under_sandbar(p), "{p}");
        }
        for p in ["sandbar.project", "AGENTS.md", "src/.sandbarr", "a/sandbar"] {
            assert!(!under_sandbar(p), "{p}");
        }
    }

    #[test]
    fn binary_by_nul_and_too_large_are_recognised() {
        assert!(is_binary(b"abc\0def"));
        assert!(!is_binary("plain text\n".as_bytes()));
        let d = tree();
        let big = std::fs::read(d.join("big.txt")).unwrap();
        assert!(big.len() as u64 > MAX_FILE_BYTES);
        assert_eq!(content_type(Path::new("a.md")), "text/markdown; charset=utf-8");
        assert_eq!(content_type(Path::new("a.png")), "image/png");
        assert_eq!(content_type(Path::new("a.json")), "application/json; charset=utf-8");
        assert_eq!(content_type(Path::new("a.weird")), "application/octet-stream");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn status_porcelain_is_parsed_with_branch_and_ahead_behind() {
        let s = parse_status("## main...origin/main [ahead 2, behind 1]\n M calc.py\nA  new.py\n?? notes.txt\nR  old.txt -> new.txt\n");
        assert_eq!((s.branch.as_deref(), s.ahead, s.behind), (Some("main"), 2, 1));
        let e: Vec<(&str, &str)> = s.entries.iter().map(|e| (e.path.as_str(), e.status.as_str())).collect();
        assert_eq!(e, [("calc.py", "M"), ("new.py", "A"), ("notes.txt", "??"), ("new.txt", "R")]);
        let s = parse_status("## main\n");
        assert_eq!((s.branch.as_deref(), s.entries.len()), (Some("main"), 0));
        let s = parse_status("## HEAD (no branch)\n");
        assert_eq!(s.branch.as_deref(), Some("HEAD (no branch)"));
        let v = s.to_value();
        assert_eq!(v["entries"], json!([]));
    }
}
