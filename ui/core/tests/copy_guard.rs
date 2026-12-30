//! Every word the user sees comes from the string table. A string literal with a space
//! inside a view file is a sentence living in code: this fails when one appears.
//!
//! This lives in ui/core so the guard runs in the runner container, where the GPUI crate
//! cannot build. It reads the view files from the repository's ui/src/ui.

use std::path::{Path, PathBuf};

fn ui_dir() -> PathBuf {
    // CARGO_MANIFEST_DIR is ui/core; ../src/ui is ui/src/ui in the same repository.
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/ui")
}

/// The string table's sources: the module per surface under `ui/core/src/strings/`. One file
/// (`src/strings.rs`) before the table was split so parallel front-end tickets stop colliding
/// in it; an id may live in any of the modules.
///
/// `mod.rs` is left out on purpose: it holds the lookup machinery and the unit tests, and a
/// test fixture that lists `("id", "sentence")` rows (the pinned sample) must not count as a
/// home for an id. A `#[cfg(test)]` section is cut from every file for the same reason: only
/// the tables a view is served from prove an id exists.
fn table_sources() -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/strings");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("the string table's modules: {}: {e}", dir.display()))
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .filter(|p| p.file_name().is_none_or(|n| n != "mod.rs"))
        .collect();
    files.sort();
    assert!(files.len() >= 2, "the string table's modules not found under {}", dir.display());
    files
        .iter()
        .map(|f| {
            let src = std::fs::read_to_string(f).unwrap();
            src.split("#[cfg(test)]").next().unwrap_or_default().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Strip `//` line comments and block comments so prose in comments does not count.
fn strip_comments(src: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        if in_str {
            out.push(bytes[i]);
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1]);
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
            out.push(b'"');
            i += 1;
            continue;
        }
        if src[i..].starts_with("//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if src[i..].starts_with("/*") {
            i += 2;
            while i < bytes.len() && !src[i..].starts_with("*/") {
                i += 1;
            }
            i += 2;
            continue;
        }
        // Push the byte as raw (non-ASCII is not expected inside code outside literals).
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// String literals in comment-stripped source (simple: no escapes spanning, no raw strings).
fn literals(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(p) = rest.find('"') {
        let after = &rest[p + 1..];
        let mut end = None;
        let mut j = 0;
        let b = after.as_bytes();
        while j < b.len() {
            if b[j] == b'\\' {
                j += 2;
                continue;
            }
            if b[j] == b'"' {
                end = Some(j);
                break;
            }
            j += 1;
        }
        let Some(e) = end else { break };
        out.push(after[..e].to_owned());
        rest = &after[e + 1..];
    }
    out
}

#[test]
fn no_view_file_holds_a_sentence() {
    let mut offenders = Vec::new();
    let mut files = vec![];
    collect_rs(&ui_dir(), &mut files);
    assert!(files.len() >= 5, "view files not found under {}", ui_dir().display());
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        for lit in literals(&strip_comments(&src)) {
            // A sentence has a word in it: separators and punctuation-only templates do not count.
            if lit.contains(' ') && lit.chars().any(char::is_alphabetic) {
                offenders.push(format!("{}: {:?}", f.strip_prefix(ui_dir()).unwrap().display(), lit));
            }
        }
    }
    assert!(offenders.is_empty(), "sentences in view code (move them to a src/strings/ module):\n{}", offenders.join("\n"));
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_rs(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn every_string_id_the_views_ask_for_exists() {
    // Collect `strings::t("…")` and `strings::tf("…")` ids from the views and check the table.
    let table = table_sources();
    let mut files = vec![];
    collect_rs(&ui_dir(), &mut files);
    let mut missing = Vec::new();
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        for lit in literals(&src) {
            if lit.contains('.') && !lit.contains(' ') && !lit.contains('{') && src.contains(&format!("strings::t(\"{lit}\")")) && !table.contains(&format!("(\"{lit}\", ")) {
                missing.push(format!("{}: {lit}", f.file_name().unwrap().to_string_lossy()));
            }
        }
    }
    assert!(missing.is_empty(), "ids used by views but not in the table:\n{}", missing.join("\n"));
}
