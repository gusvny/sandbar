//! A unified diff read back as one section per file, so a view can list the files and show
//! the change of the one the user picked without asking the server again.

/// The path of a file and the lines of its section, in the order the diff has them.
pub fn files(d: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in d.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            out.push((header_path(rest), String::new()));
        }
        if let Some((_, text)) = out.last_mut() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(line);
        }
    }
    out
}

/// The new path of a `diff --git a/… b/…` header, without `b/`. Git leaves a path with a
/// space unquoted, so the ` b/` before the new path is the separator; when it quotes both
/// paths, the second word is the new path.
fn header_path(rest: &str) -> String {
    let rest = rest.trim_start();
    if rest.starts_with('"') {
        let (_, after_first) = word(rest);
        let (second, _) = word(after_first);
        let path = if second.is_empty() { word(rest).0 } else { second };
        return path.strip_prefix("b/").unwrap_or(path).to_owned();
    }
    if let Some(rest) = rest.strip_prefix("a/") {
        return match rest.find(" b/") {
            Some(i) => rest[i + 3..].to_owned(),
            None => rest.to_owned(),
        };
    }
    rest.to_owned()
}

fn word(s: &str) -> (&str, &str) {
    let s = s.trim_start_matches(' ');
    if let Some(rest) = s.strip_prefix('"') {
        let mut end = None;
        let bytes = rest.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                end = Some(i);
                break;
            }
            i += 1;
        }
        match end {
            Some(e) => (&rest[..e], &rest[e + 1..]),
            None => (rest, ""),
        }
    } else {
        match s.find(' ') {
            Some(i) => (&s[..i], &s[i..]),
            None => (s, ""),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/calc.py b/calc.py\nindex 111..222 100644\n--- a/calc.py\n+++ b/calc.py\n@@ -1,2 +1,2 @@\n-    return a // b\n+    return a / b\ndiff --git a/old.txt b/new.txt\nsimilarity index 90%\nrename from old.txt\nrename to new.txt\n--- a/old.txt\n+++ b/new.txt\n@@ -1 +1 @@\n-one\n+two\n";

    #[test]
    fn sections_follow_the_file_headers() {
        let f = files(DIFF);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].0, "calc.py");
        assert!(f[0].1.starts_with("diff --git a/calc.py b/calc.py"));
        assert!(f[0].1.contains("+    return a / b"));
        assert_eq!(f[1].0, "new.txt");
        assert!(f[1].1.contains("-one\n+two"));
    }

    #[test]
    fn a_diff_without_files_is_empty() {
        assert!(files("").is_empty());
        assert!(files("\n").is_empty());
    }

    #[test]
    fn a_path_with_spaces_is_read_either_way() {
        let plain = "diff --git a/a b.txt b/a b.txt\n+one\n";
        assert_eq!(files(plain)[0].0, "a b.txt");
        let quoted = "diff --git \"a/a b.txt\" \"b/a b.txt\"\n+one\n";
        assert_eq!(files(quoted)[0].0, "a b.txt");
    }
}
