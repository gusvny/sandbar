//! Key-like string scan for what `land-only` is about to commit on a person's behalf.
//!
//! `land-only` runs `git add -A` on the user's main checkout: an untracked file holding a
//! key would be committed into history. Before staging, the files that would be added are
//! scanned for key-like patterns; on a match the repository is skipped and the FILE NAMES
//! (never the strings) are the skip reason.
#![allow(unreachable_pub)]
use std::path::Path;

/// The patterns, as plain text rules (compiled once). Each names the kind it recognises.
pub struct KeyPattern {
    pub kind: &'static str,
    pub re: regex::Regex,
}

/// The patterns `land-only` refuses on.
pub fn patterns() -> Vec<KeyPattern> {
    vec![
        KeyPattern { kind: "openai-like key", re: regex::Regex::new(r"sk-[A-Za-z0-9]{16,}").unwrap() },
        KeyPattern { kind: "aws access key id", re: regex::Regex::new(r"AKIA[0-9A-Z]{16}").unwrap() },
        KeyPattern { kind: "private key block", re: regex::Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----").unwrap() },
        KeyPattern { kind: "assigned api key", re: regex::Regex::new(r#"(?i)api[_-]?key\s*[:=]\s*["'][A-Za-z0-9_\-]{20,}"#).unwrap() },
    ]
}

/// The files `git add -A` would stage: tracked modifications and deletions, and untracked
/// files not ignored (what porcelain lists as ` M`, `M `, ` D`, `A `, `??`, `R`).
pub fn would_add(dir: &Path) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let out = crate::project::git(dir, &["ls-files", "-m", "-d", "-o", "--exclude-standard", "-z"])?;
    Ok(out.split('\0').filter(|s| !s.is_empty()).map(std::path::PathBuf::from).collect())
}

/// One finding: the file and the KIND of key-like string (never the string itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    pub kind: &'static str,
}

/// Scan the files for key-like strings. Binary files (a NUL in the head) are skipped; so
/// are files over `max_bytes` (a key in a huge file is unlikely; the cost is not). Returns
/// the findings in path order.
pub fn scan(dir: &Path, files: &[std::path::PathBuf], max_bytes: u64) -> Vec<Finding> {
    let pats = patterns();
    let mut out = Vec::new();
    for f in files {
        let full = dir.join(f);
        let Ok(md) = std::fs::metadata(&full) else { continue };
        if !md.is_file() || md.len() > max_bytes {
            continue;
        }
        let Ok(bytes) = std::fs::read(&full) else { continue };
        if bytes.iter().take(64 << 10).any(|b| *b == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        for p in &pats {
            if p.re.is_match(&text) {
                out.push(Finding { path: f.to_string_lossy().into_owned(), kind: p.kind });
                break;
            }
        }
    }
    out
}

/// The skip reason for a scan with findings: the file names and the kind, never the string.
pub fn reason(findings: &[Finding]) -> String {
    let listed = findings.iter().map(|f| format!("{} ({})", f.path, f.kind)).collect::<Vec<_>>().join(", ");
    format!("key-like string in file(s) that would be committed: {listed}; nothing was staged")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> std::path::PathBuf {
        let d = crate::test_dir("secret-scan");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        crate::project::git(&d, &["init", "-q", "-b", "main"]).unwrap();
        std::fs::write(d.join("calc.py"), "print(1)\n").unwrap();
        crate::project::git(&d, &["add", "-A"]).unwrap();
        crate::project::git(&d, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]).unwrap();
        d
    }

    #[test]
    fn the_patterns_match_keys_and_not_ordinary_text() {
        let pats = patterns();
        let m = |t: &str| pats.iter().any(|p| p.re.is_match(t));
        assert!(m("token = sk-abcdefghijklmnopqrst")); // no-secrets-test
        assert!(m("AKIAABCDEFGHIJKLMNOP")); // no-secrets-test
        assert!(m("-----BEGIN RSA PRIVATE KEY-----")); // no-secrets-test
        assert!(m("-----BEGIN PRIVATE KEY-----")); // no-secrets-test
        assert!(m("API_KEY = \"abcdefghijklmnopqrstuvwxyz0123\"")); // no-secrets-test
        assert!(m("api-key: 'ABCDEFGHIJKLMNOPQRSTUVWXYZ2345'")); // no-secrets-test
        assert!(!m("sk-short"));
        assert!(!m("AKIAtoolong lowercase"));
        assert!(!m("-----BEGIN CERTIFICATE-----"));
        assert!(!m("api_key = \"short\""));
        assert!(!m("the task says: risk-assessment,skiing,AKIAnone"));
        assert!(!m("def add(a, b):\n    return a + b\n"));
    }

    #[test]
    fn the_files_git_add_A_would_stage_are_listed() {
        let d = repo();
        std::fs::write(d.join("calc.py"), "print(2)\n").unwrap();
        std::fs::write(d.join("new.txt"), "new").unwrap();
        std::fs::write(d.join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(d.join("ignored.txt"), "x").unwrap();
        let mut files: Vec<String> = would_add(&d).unwrap().iter().map(|p| p.to_string_lossy().into_owned()).collect();
        files.sort();
        assert_eq!(files, [".gitignore", "calc.py", "new.txt"], "ignored files are not added");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_fake_key_in_an_untracked_file_is_found_by_name_only() {
        let d = repo();
        std::fs::write(d.join("notes.txt"), "for the test use sk-abcdefghijklmnopqrst\n").unwrap(); // no-secrets-test
        std::fs::write(d.join("clean.py"), "x = 1\n").unwrap();
        std::fs::write(d.join("blob.bin"), b"a\0b").unwrap();
        let files = would_add(&d).unwrap();
        let findings = scan(&d, &files, 1 << 20);
        assert_eq!(findings, [Finding { path: "notes.txt".into(), kind: "openai-like key" }]);
        let r = reason(&findings);
        assert!(r.contains("notes.txt") && !r.contains("abcdefghijklmnopqrst"), "{r}");
        let _ = std::fs::remove_dir_all(d);
    }
}
