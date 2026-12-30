use serde::{Deserialize, Serialize};

use crate::types::{ConflictResolutionReview, RepoTarget};

pub(crate) const DEFAULT_DIFF_CAP: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolutionReviewDiffIn {
    pub repos: Vec<RepoTarget>,
    pub bases: std::collections::BTreeMap<String, String>,
    pub paths: Vec<String>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

pub(crate) fn resolution_review_diff(input: &ResolutionReviewDiffIn) -> ConflictResolutionReview {
    let cap = input.max_bytes.unwrap_or(DEFAULT_DIFF_CAP).max(256);
    let mut full = String::new();
    for repo in &input.repos {
        let Some(base) = input.bases.get(&repo.id) else { continue };
        let dir = std::path::Path::new(&repo.worktree);
        let diff = crate::project::git_clean_env_bytes(dir, &[], &["diff", "--no-ext-diff", base.as_str()]);
        let untracked = crate::project::git_clean_env_bytes(dir, &[], &["ls-files", "--others", "--exclude-standard"]);
        let diff_text = match &diff {
            Ok(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            Err(e) => format!("(git diff against {base} failed in {}: {e:#})\n", repo.id),
        };
        let untracked_text = match &untracked {
            Ok(bytes) => String::from_utf8_lossy(bytes).trim().to_owned(),
            Err(_) => String::new(),
        };
        if diff_text.trim().is_empty() && untracked_text.is_empty() {
            continue;
        }
        full.push_str(&format!("### repository {} (pre-resolution {} to resolved worktree)\n", repo.id, &base[..base.len().min(12)]));
        if !diff_text.trim().is_empty() {
            full.push_str(&diff_text);
            if !full.ends_with('\n') {
                full.push('\n');
            }
        }
        if !untracked_text.is_empty() {
            full.push_str("Untracked files added since the pre-resolution state:\n");
            full.push_str(&untracked_text);
            full.push('\n');
        }
        full.push('\n');
    }
    if full.is_empty() {
        full.push_str("(the resolution round left no diff from the pre-resolution tree)\n");
    }
    let total = full.len();
    let truncated = total > cap;
    if truncated {
        let mut end = cap;
        while !full.is_char_boundary(end) {
            end -= 1;
        }
        full.truncate(end);
        full.push_str(&format!("\n[... conflict-resolution delta diff truncated: showing {end} of {total} bytes ...]\n"));
    }
    ConflictResolutionReview { paths: input.paths.clone(), delta_diff: full, truncated }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn git(dir: &Path, args: &[&str]) -> String {
        crate::project::git_clean(dir, args).unwrap()
    }

    fn make_repo(dir: &Path, files: &[(&str, &str)]) -> RepoTarget {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        for (path, content) in files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
        git(dir, &["add", "-A"]);
        git(dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "base"]);
        let base = git(dir, &["rev-parse", "HEAD"]);
        RepoTarget { id: dir.file_name().unwrap().to_string_lossy().into_owned(), branch: "bot/x".into(), mode: "fast-forward".into(), base_commit: base, worktree: dir.to_string_lossy().into_owned() }
    }

    #[test]
    fn multi_repo_delta_diff_covers_non_conflict_changes_and_committed_and_uncommitted_edits() {
        let d = crate::test_dir("resolution-diff-multi");
        let a = make_repo(&d.join("app"), &[("src/a.rs", "fn a() { 1 }\n"), ("src/other.rs", "let x = 1;\n")]);
        let b = make_repo(&d.join("core"), &[("src/b.rs", "fn b() { 2 }\n")]);
        std::fs::write(Path::new(&a.worktree).join("src/a.rs"), "fn a() { both_sides() }\n").unwrap();
        crate::project::git_clean(Path::new(&a.worktree), &["add", "src/a.rs"]).unwrap();
        crate::project::git_clean(Path::new(&a.worktree), &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "resolve"]).unwrap();
        std::fs::write(Path::new(&a.worktree).join("src/other.rs"), "let x = 99\n").unwrap();
        std::fs::write(Path::new(&a.worktree).join("new.txt"), "added by resolution\n").unwrap();
        std::fs::write(Path::new(&b.worktree).join("src/b.rs"), "fn b() { kept_intent() }\n").unwrap();
        let mut bases = std::collections::BTreeMap::new();
        bases.insert(a.id.clone(), a.base_commit.clone());
        bases.insert(b.id.clone(), b.base_commit.clone());
        let out = resolution_review_diff(&ResolutionReviewDiffIn {
            repos: vec![a, b],
            bases,
            paths: vec!["app:src/a.rs".into(), "core:src/b.rs".into()],
            max_bytes: None,
        });
        assert!(!out.truncated);
        assert!(out.delta_diff.contains("both_sides()") && out.delta_diff.contains("kept_intent()"), "{}", out.delta_diff);
        assert!(out.delta_diff.contains("let x = 99"), "non-conflict edit must be in the delta diff: {}", out.delta_diff);
        assert!(out.delta_diff.contains("new.txt"), "untracked resolution file is named: {}", out.delta_diff);
        assert!(out.delta_diff.contains("repository app") && out.delta_diff.contains("repository core"));
        assert_eq!(out.paths, vec!["app:src/a.rs", "core:src/b.rs"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_diff_over_the_cap_is_truncated_on_a_char_boundary_and_says_so() {
        let d = crate::test_dir("resolution-diff-cap");
        let a = make_repo(&d.join("app"), &[("big.txt", "old line\n")]);
        std::fs::write(Path::new(&a.worktree).join("big.txt"), "é".repeat(40_000)).unwrap();
        let mut bases = std::collections::BTreeMap::new();
        bases.insert(a.id.clone(), a.base_commit.clone());
        let out = resolution_review_diff(&ResolutionReviewDiffIn {
            repos: vec![a],
            bases,
            paths: vec![],
            max_bytes: Some(2000),
        });
        assert!(out.truncated);
        assert!(out.delta_diff.contains("conflict-resolution delta diff truncated"), "{}", &out.delta_diff[out.delta_diff.len() - 120..]);
        assert!(out.delta_diff.len() < 2200, "cap plus notice: {}", out.delta_diff.len());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
