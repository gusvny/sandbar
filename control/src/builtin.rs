//! The built-in verification tools.
//!
//! Unlike a command verification, these run in the control-plane process: they read the
//! task's changed worktrees and the project file directly (no container, no image change).
//! A tool returns every finding; red means at least one finding, green means none. A tool
//! that cannot run (a missing worktree, an unreadable file) is an error, which the activity
//! turns into a red row with the named cause.
//!
//! A line that ends in `no-secrets-test` (for example `// no-secrets-test`,
//! `# no-secrets-test` or `-- no-secrets-test`) is skipped by every no-secrets rule. The
//! marker is for the tool's own test fixtures: a deliberate fake secret must not make the
//! tool red on its own source.
#![allow(unreachable_pub)]
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use attempt::{EARLIER_ATTEMPT_WAIT, LEFTOVER_GRACE};
use crate::build_cache::BuildCache;

mod attempt;
mod host_command;
pub(crate) use host_command::{Stopped, host_command};
#[cfg(test)]
use host_command::HOST_COMMAND_STOPPED_WHY;

/// The built-in verification tools a project may name as `tool = "builtin.<name>"`.
pub const BUILTIN_TOOLS: &[&str] = &["builtin.no-secrets", "builtin.no-comments", "builtin.frontmatter", "builtin.ui-events", "builtin.process-table", "builtin.mac-sandbox"];
/// Alias used by callers that think of these as verification kinds.
pub const TOOLS: &[&str] = BUILTIN_TOOLS;
pub const NO_SECRETS: &str = "builtin.no-secrets";
pub const NO_COMMENTS: &str = "builtin.no-comments";
pub const FRONTMATTER: &str = "builtin.frontmatter";
pub const UI_EVENTS: &str = "builtin.ui-events";
pub const PROCESS_TABLE: &str = "builtin.process-table";
pub const MAC_SANDBOX: &str = "builtin.mac-sandbox";
pub const NO_SECRETS_NAME: &str = NO_SECRETS;
pub const NO_COMMENTS_NAME: &str = NO_COMMENTS;
pub const FRONTMATTER_NAME: &str = FRONTMATTER;
pub const UI_EVENTS_NAME: &str = UI_EVENTS;
/// The command `builtin.ui-events` runs on the host: the front-end's real-event tests in the
/// release profile, exactly as the Mac gate runs them.
pub const UI_EVENTS_COMMAND: &str = "cd ui && cargo test --locked --release --features ui-tests";
pub const UI_EVENTS_SUITE: &str = "ui-events";
pub const PROCESS_TABLE_SUITE: &str = "process-table";
pub const PROCESS_TABLE_COMMAND: &str = "sh verify.sh --process-table";
pub const MAC_SANDBOX_SUITE: &str = "mac-sandbox";
pub const MAC_SANDBOX_COMMAND: &str = "sh verify.sh --host-gate";
pub const ATTACHED_ENV: &str = "SANDBAR_SCCACHE_ATTACHED";

pub struct HostSuite {
    pub tool: &'static str,
    pub suite: &'static str,
    pub command: &'static str,
    pub what: &'static str,
    pub needs_the_mac: &'static str,
    pub build_dir: Option<&'static str>,
}

pub const HOST_SUITES: &[HostSuite] = &[
    HostSuite { tool: UI_EVENTS, suite: UI_EVENTS_SUITE, command: UI_EVENTS_COMMAND, what: "the front-end's real-event tests", needs_the_mac: "need GPUI's test platform, which builds on the Mac only", build_dir: Some("ui/target") },
    HostSuite { tool: PROCESS_TABLE, suite: PROCESS_TABLE_SUITE, command: PROCESS_TABLE_COMMAND, what: "the tests that read the process table", needs_the_mac: "need a working ps and run on the Mac, next to the gate", build_dir: None },
    HostSuite { tool: MAC_SANDBOX, suite: MAC_SANDBOX_SUITE, command: MAC_SANDBOX_COMMAND, what: "the tests of the command runner under /usr/bin/sandbox-exec", needs_the_mac: "are compiled on the Mac only and run their commands under it", build_dir: None },
];

pub fn host_suite(tool: &str) -> Option<&'static HostSuite> {
    HOST_SUITES.iter().find(|suite| suite.tool == tool)
}

pub fn is_builtin(name: &str) -> bool {
    BUILTIN_TOOLS.contains(&name)
}

/// Alias for callers that name the check rather than the constant.
pub fn known(name: &str) -> bool {
    is_builtin(name)
}

pub const NOT_RUN: &str = "not-run";
pub const NOT_KNOWN: &str = "not run: unknown to this control plane";

pub fn unknown_warning(kind: &str, id: &str, version: &str) -> String {
    format!("{kind} {id}: not known to this control plane ({version}); needs a newer release")
}

pub fn registry_names(source: &str, const_name: &str) -> Vec<String> {
    let needle = format!("const {const_name}");
    let mut rest = source;
    loop {
        let Some(at) = rest.find(&needle) else { return Vec::new() };
        let after = &rest[at + needle.len()..];
        rest = after;
        match after.chars().next() {
            Some(c) if c == ':' || c == '=' || c.is_whitespace() => {}
            _ => continue,
        }
        let Some(eq) = after.find('=') else { return Vec::new() };
        let Some(list) = after[eq + 1..].trim_start().strip_prefix("&[") else { continue };
        let mut names = Vec::new();
        let mut chars = list.chars();
        while let Some(c) = chars.next() {
            match c {
                ']' => break,
                '"' => {
                    let name: String = chars.by_ref().take_while(|c| *c != '"').collect();
                    names.push(name);
                }
                _ => {}
            }
        }
        return names;
    }
}

/// One repository's added range: `git diff base..head` is what the task changed.
#[derive(Debug, Clone)]
pub struct RepoDiff {
    pub repo: String,
    pub worktree: PathBuf,
    pub base: String,
    pub head: String,
    pub landing_base: Option<String>,
}

impl RepoDiff {
    pub fn new(repo: impl Into<String>, worktree: impl Into<PathBuf>, base: impl Into<String>, head: impl Into<String>) -> Self {
        Self { repo: repo.into(), worktree: worktree.into(), base: base.into(), head: head.into(), landing_base: None }
    }

    pub fn rebased_onto(mut self, landing_base: impl Into<String>) -> Self {
        self.landing_base = Some(landing_base.into());
        self
    }

    pub fn measured_base(&self) -> String {
        own_base(self)
    }

    pub fn measured_range(&self) -> String {
        format!("{}..{}", self.measured_base(), self.head)
    }
}

pub fn own_diff(repo: RepoDiff, rows: &[crate::store::ActivityRow]) -> RepoDiff {
    let onto = rows
        .iter()
        .filter(|r| r.kind == "rebase" && matches!(r.status.as_deref(), Some("rebased" | "conflict")))
        .filter_map(|r| {
            let result = r.result.as_ref()?;
            if result.get("repo")?.as_str()? != repo.repo {
                return None;
            }
            result.get("onto")?.as_str().map(str::to_owned)
        })
        .next_back();
    match onto {
        Some(base) if !recorded_base_is_newer(&repo, &base) => repo.rebased_onto(base),
        _ => repo,
    }
}

fn recorded_base_is_newer(repo: &RepoDiff, onto: &str) -> bool {
    let recorded = repo.base.trim();
    if recorded.is_empty() || recorded == onto {
        return false;
    }
    let known = crate::project::git_raw(&repo.worktree, &["rev-parse", "--verify", "--quiet", &format!("{recorded}^{{commit}}")]).is_ok();
    let later = crate::project::git_raw(&repo.worktree, &["merge-base", "--is-ancestor", onto, recorded]).is_ok();
    known && later
}

/// One finding. `line` is 1-based; a commit-message finding names the commit as its file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub repo: String,
    pub file: String,
    pub line: usize,
    pub rule: String,
    pub excerpt: String,
}

impl Finding {
    pub fn new(repo: impl Into<String>, file: impl Into<String>, line: usize, rule: impl Into<String>, excerpt: impl Into<String>) -> Self {
        Self { repo: repo.into(), file: file.into(), line, rule: rule.into(), excerpt: excerpt.into() }
    }
}

/// What one built-in run concluded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    /// green | red
    pub verdict: String,
    pub findings: Vec<Finding>,
    /// Why the tool could not run, when it could not. A cannot-run report is always red.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// A note on a green report: the host event tests say "not run here" where GPUI cannot
    /// build, so the item is red only where it can run and fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<Stopped>,
}

impl Report {
    pub fn from_findings(findings: Vec<Finding>) -> Self {
        let verdict = if findings.is_empty() { "green" } else { "red" };
        Self { verdict: verdict.into(), findings, error: None, note: None, stopped: None }
    }

    pub fn cannot_run(error: impl Into<String>) -> Self {
        Self { verdict: "red".into(), findings: Vec::new(), error: Some(error.into()), note: None, stopped: None }
    }

    pub fn not_run(note: impl Into<String>) -> Self {
        Self { verdict: NOT_RUN.into(), findings: Vec::new(), error: None, note: Some(note.into()), stopped: None }
    }

    pub fn stopped(note: impl Into<String>, stopped: Stopped) -> Self {
        Self { verdict: NOT_RUN.into(), findings: Vec::new(), error: None, note: Some(note.into()), stopped: Some(stopped) }
    }
}

/// Redact a secret to its first four characters. The rest is never put in a row, a log or
/// an API response.
pub fn redact(secret: &str) -> String {
    let end = secret.char_indices().nth(4).map(|(i, _)| i).unwrap_or(secret.len());
    format!("{}…", &secret[..end])
}

struct SecretRule {
    name: &'static str,
    re: regex::Regex,
}

struct SecretMatch<'a> {
    rule: &'static str,
    /// The unredacted value, used only for allowlist matching.
    secret: &'a str,
    /// What the finding shows: a redacted value, or for an assignment, why it matched.
    excerpt: String,
}

pub const SECRET_PATTERNS: &[(&str, &str)] = &[
    ("openai-key", r"\bsk-[A-Za-z0-9_-]{20,}"),
    ("aws-access-key", r"AKIA[0-9A-Z]{16}"),
    ("github-token", r"(?:ghp_|gho_|github_pat_)[A-Za-z0-9_]{20,}"),
    ("slack-token", r"xox[A-Za-z]?-[A-Za-z0-9-]{10,}"),
    ("google-api-key", r"AIza[0-9A-Za-z_-]{20,}"),
    ("jwt", r"eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]{8,})?"),
    ("private-key", r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----"),
];
pub const SECRET_NAME_WORDS: &[&str] = &["secret", "token", "password", "passwd", "apikey", "accesskey", "privatekey", "auth", "bearer", "credential", "credentials"];
pub const SECRET_NAME_PAIRS: &[(&str, &str)] = &[("api", "key"), ("access", "key"), ("private", "key")];
pub const SECRET_FIXTURE_MARKER: &str = "no-secrets-test";
pub const SECRET_ALLOWLIST: &str = ".sandbar/no-secrets-allow";
pub const SECRET_KEY_MIN_LEN: usize = 16;
pub const SECRET_KEY_MIN_CLASSES: usize = 2;
pub const SECRET_KEY_MIN_RUN: usize = 8;

fn secret_rules() -> Vec<SecretRule> {
    SECRET_PATTERNS.iter().map(|&(name, pattern)| SecretRule { name, re: regex::Regex::new(pattern).unwrap() }).collect()
}

/// Split an assignment name into lower-case snake/camel segments, so `maxTokensField` is
/// `max`, `tokens`, `field` and `access_key` is `access`, `key`.
fn name_segments(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut out = Vec::new();
    let mut current = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_ascii_alphanumeric() {
            if !current.is_empty() {
                out.push(current.to_ascii_lowercase());
                current.clear();
            }
            continue;
        }
        if !current.is_empty() {
            let prev = chars[i - 1];
            let next = chars.get(i + 1).copied();
            let lower_to_upper = (prev.is_ascii_lowercase() || prev.is_ascii_digit()) && c.is_ascii_uppercase();
            let acronym_to_word = prev.is_ascii_uppercase() && c.is_ascii_uppercase() && next.is_some_and(|n| n.is_ascii_lowercase());
            if lower_to_upper || acronym_to_word {
                out.push(current.to_ascii_lowercase());
                current.clear();
            }
        }
        current.push(c);
    }
    if !current.is_empty() {
        out.push(current.to_ascii_lowercase());
    }
    out
}

/// The assigned-secret rule fires only when the name has a secret word as a whole word or
/// snake/camel segment. `maxTokensField` and `tokenize` are names, not credentials.
fn secret_name(name: &str) -> bool {
    let segments = name_segments(name);
    if segments.iter().any(|s| SECRET_NAME_WORDS.contains(&s.as_str())) {
        return true;
    }
    segments.windows(2).any(|w| SECRET_NAME_PAIRS.contains(&(w[0].as_str(), w[1].as_str())))
}

fn key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+' | '=')
}

fn identifier(token: &str) -> bool {
    let mut chars = token.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A bare identifier is a reference, except for a long all-lowercase token: that is the
/// shape of a key pasted without quotes, which the assigned-secret rule should still catch.
fn reference_identifier(token: &str) -> bool {
    token.chars().any(|c| c == '_' || c.is_ascii_uppercase())
}

fn reference_value(value: &str) -> bool {
    let value = value.trim_start();
    if value.is_empty() || value.starts_with('$') {
        return true;
    }
    // Windows-style `%NAME%`, with or without punctuation after the closing percent.
    if let Some(rest) = value.strip_prefix('%') {
        if let Some(end) = rest.find('%') {
            if identifier(&rest[..end]) {
                return true;
            }
        }
    }
    const PREFIXES: &[&str] = &[
        "process.env.",
        "import.meta.env.",
        "os.environ",
        "os.getenv",
        "std::env::var",
        "env::var",
    ];
    if PREFIXES.iter().any(|p| value.starts_with(p)) {
        return true;
    }
    // Member reads and calls (`config.api_key`, `settings["token"]`, `getToken()`).
    let expr = value
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | ',' | ')' | ']' | '}'))
        .next()
        .unwrap_or("");
    let mut chars = expr.chars();
    let Some(first) = chars.next() else { return true };
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    expr.contains('.') || expr.contains("::") || expr.contains('[') || expr.contains('(')
}

/// A quoted literal is a reference only when its whole content is one: a shell or Windows
/// variable (`$X`, `${X}`, `%X%`) or an environment/member read (`process.env.X`,
/// `os.environ["X"]`, `std::env::var("X")`, `config.api_key`). A reference among other
/// characters (`prefix-$X`) is still a literal.
fn quoted_reference(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return false;
    }
    let shell = value
        .strip_prefix("${")
        .and_then(|v| v.strip_suffix('}'))
        .or_else(|| value.strip_prefix('%').and_then(|v| v.strip_suffix('%')))
        .or_else(|| value.strip_prefix('$'));
    if shell.is_some_and(identifier) {
        return true;
    }
    // Member reads and calls, including the environment shapes above. Requiring the whole
    // value to be one expression keeps a string that merely mentions a reference literal.
    quoted_member_reference(value)
}

/// One identifier segment of a member expression (`env`, `SANDBAR_GATEWAY_TOKEN`).
fn member_segment(value: &str, start: usize) -> Option<usize> {
    let bytes = value.as_bytes();
    let first = *bytes.get(start)?;
    if !(first.is_ascii_alphabetic() || matches!(first, b'_' | b'$')) {
        return None;
    }
    let mut i = start + 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'$')) {
        i += 1;
    }
    Some(i)
}

/// A whole member expression: identifier segments joined by `.`, `::`, `[...]` or `(...)`.
/// A suffix after the expression (`prefix-process.env.X`) is not one.
fn quoted_member_reference(value: &str) -> bool {
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    let bytes = value.as_bytes();
    let Some(mut i) = member_segment(value, 0) else { return false };
    let mut connectors = 0;
    while i < bytes.len() {
        if bytes[i] == b'.' {
            let Some(end) = member_segment(value, i + 1) else { return false };
            i = end;
        } else if value[i..].starts_with("::") {
            let Some(end) = member_segment(value, i + 2) else { return false };
            i = end;
        } else if bytes[i] == b'[' {
            let Some(end) = value[i + 1..].find(']').map(|p| i + 1 + p) else { return false };
            if end == i + 1 {
                return false;
            }
            i = end + 1;
        } else if bytes[i] == b'(' {
            let Some(end) = value[i + 1..].find(')').map(|p| i + 1 + p) else { return false };
            let inner = &value[i + 1..end];
            if inner.contains('(') || inner.contains(')') {
                return false;
            }
            i = end + 1;
        } else {
            return false;
        }
        connectors += 1;
    }
    connectors > 0
}

/// Trailing punctuation ends a value; it is not part of the key.
fn trim_trailing_punctuation(value: &str) -> &str {
    value.trim_end_matches(|c: char| matches!(c, ';' | ',' | ':' | '!' | '?'))
}

fn longest_key_run(value: &str) -> usize {
    let mut best = 0;
    let mut run = 0;
    for c in value.chars() {
        if key_char(c) {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    best
}

/// A plain, dotted, dashed or underscored word (`max_tokens`, `workspace-write`,
/// `deepseek-v4-flash`, `someCamelCaseValue`) is a name, not a key.
fn word_like(value: &str) -> bool {
    value
        .split(|c: char| matches!(c, '_' | '-' | '.'))
        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// A value looks like a key when it is long, has no whitespace, mixes at least two
/// character classes and keeps a run of key characters. The known token shapes are matched
/// by their own rules before this one.
fn key_like(value: &str) -> bool {
    if value.chars().count() < SECRET_KEY_MIN_LEN || value.chars().any(char::is_whitespace) {
        return false;
    }
    let mut lower = false;
    let mut upper = false;
    let mut digit = false;
    let mut symbol = false;
    for c in value.chars() {
        if c.is_ascii_lowercase() {
            lower = true;
        } else if c.is_ascii_uppercase() {
            upper = true;
        } else if c.is_ascii_digit() {
            digit = true;
        } else {
            symbol = true;
        }
    }
    let classes = [lower, upper, digit, symbol].into_iter().filter(|x| *x).count();
    classes >= SECRET_KEY_MIN_CLASSES && !word_like(value) && longest_key_run(value) >= SECRET_KEY_MIN_RUN
}

fn assigned_value(value: &str) -> Option<&str> {
    let value = value.trim_start();
    if value.is_empty() {
        return None;
    }
    if let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'' | '`')) {
        let rest = &value[quote.len_utf8()..];
        let mut escaped = false;
        let end = rest.char_indices().find_map(|(i, c)| {
            if escaped {
                escaped = false;
                return None;
            }
            if c == '\\' {
                escaped = true;
                return None;
            }
            (c == quote).then_some(i)
        })?;
        let literal = &rest[..end];
        let trimmed = trim_trailing_punctuation(literal.trim());
        if trimmed.is_empty() || quoted_reference(trimmed) {
            return None;
        }
        return key_like(trimmed).then_some(trimmed);
    }
    if reference_value(value) {
        return None;
    }
    let end = value.find(|c: char| !key_char(c)).unwrap_or(value.len());
    let token = trim_trailing_punctuation(&value[..end]);
    if token.len() < 16 {
        return None;
    }
    if identifier(token) && reference_identifier(token) {
        return None;
    }
    key_like(token).then_some(token)
}

fn assignment_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// Find the first assignment to a secret-named field whose value looks like a literal key.
/// Scanning every `:`/`=` on the line (rather than the first assignment) keeps object
/// literals with several fields working, for example `maxTokensField: "max_tokens", apiKey: ...`.
fn assigned_secret(line: &str) -> Option<(&str, &str)> {
    for (idx, op) in line.char_indices() {
        if op != ':' && op != '=' {
            continue;
        }
        let rest = &line[idx + op.len_utf8()..];
        let prefix = &line[..idx];
        let prev = prefix.chars().next_back();
        if op == ':' {
            if rest.starts_with(':') || prev == Some(':') {
                continue;
            }
        } else {
            if rest.starts_with('=') || rest.starts_with('>') {
                continue;
            }
            if prev.is_some_and(|c| matches!(c, '!' | '<' | '>' | '=' | '+' | '-' | '*' | '/' | '%' | '&' | '|' | '^' | '~')) {
                continue;
            }
        }
        let before = prefix.trim_end().trim_end_matches(|c: char| matches!(c, '"' | '\'' | '`'));
        // The last character that is not part of a name ends here; a multibyte character (a
        // Chinese colon, for example) is three bytes wide, so step past its whole length.
        let start = before
            .char_indices()
            .rev()
            .find(|(_, c)| !assignment_name_char(*c))
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);
        let name = &before[start..];
        if name.is_empty() || !secret_name(name) {
            continue;
        }
        if let Some(value) = assigned_value(rest) {
            return Some((name, value));
        }
    }
    None
}

fn marked_as_test_fixture(line: &str) -> bool {
    line.trim_end().ends_with(SECRET_FIXTURE_MARKER)
}

/// The first secret-like match in one line, if any. A line carrying the
/// `no-secrets-test` marker is skipped by every rule.
fn match_secret<'a>(line: &'a str, rules: &'a [SecretRule]) -> Option<SecretMatch<'a>> {
    if marked_as_test_fixture(line) {
        return None;
    }
    for r in rules {
        if let Some(m) = r.re.find(line) {
            return Some(SecretMatch { rule: r.name, secret: m.as_str(), excerpt: redact(m.as_str()) });
        }
    }
    if let Some((name, secret)) = assigned_secret(line) {
        let excerpt = format!("a value that looks like a key is assigned to `{name}` ({})", redact(secret));
        return Some(SecretMatch { rule: "assigned-secret", secret, excerpt });
    }
    None
}

fn allow_patterns(repo: &RepoDiff) -> anyhow::Result<Vec<regex::Regex>> {
    allow_patterns_at(&repo.worktree)
}

fn allow_patterns_at(root: &Path) -> anyhow::Result<Vec<regex::Regex>> {
    let p = root.join(SECRET_ALLOWLIST);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => bail!("cannot read {}: {e}", p.display()),
    };
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let re = regex::Regex::new(line).with_context(|| format!("invalid regular expression in {} line {}: {line:?}", p.display(), i + 1))?;
        out.push(re);
    }
    Ok(out)
}

/// The root of the checkout a history file lives in, when it is under one.
fn checkout_root(path: &Path) -> Option<PathBuf> {
    path.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

fn allowed(patterns: &[regex::Regex], secret: &str, line: &str) -> bool {
    patterns.iter().any(|p| p.is_match(secret) || p.is_match(line))
}

fn deadline_hit(deadline: Instant) -> bool {
    Instant::now() >= deadline
}

/// Parse `git diff --unified=0` and visit every added line with its path and 1-based line.
fn added_lines(diff: &str, mut visit: impl FnMut(&str, usize, &str)) {
    let hunk = regex::Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@").unwrap();
    let mut path = String::new();
    let mut line_no = 0usize;
    let mut in_hunk = false;
    for line in diff.split('\n') {
        if let Some(rest) = line.strip_prefix("+++ ") {
            let p = rest.trim();
            path = if p == "/dev/null" { String::new() } else { p.strip_prefix("b/").unwrap_or(p).to_owned() };
            in_hunk = false;
            continue;
        }
        if line.starts_with("--- ") {
            continue;
        }
        if line.starts_with("@@") {
            if let Some(c) = hunk.captures(line) {
                line_no = c.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(1);
                in_hunk = true;
            }
            continue;
        }
        if !in_hunk || path.is_empty() {
            continue;
        }
        if let Some(added) = line.strip_prefix('+') {
            visit(&path, line_no, added);
            line_no += 1;
        } else if line.starts_with('-') {
            // a removed line does not advance the new file's line number
        } else if line.starts_with(' ') || line.is_empty() {
            line_no += 1;
        } else {
            // "\ No newline at end of file" and any similar marker
            in_hunk = false;
        }
    }
}

fn own_base(repo: &RepoDiff) -> String {
    let onto = repo.landing_base.as_deref().map(str::trim).filter(|b| !b.is_empty()).unwrap_or(&repo.base);
    let known = crate::project::git_raw(&repo.worktree, &["rev-parse", "--verify", "--quiet", &format!("{onto}^{{commit}}")]).is_ok();
    if known { onto.to_owned() } else { repo.base.clone() }
}

/// `builtin.no-secrets`: scan the added lines of each worktree's base..HEAD diff, the
/// task's commit messages, and any history file it produced. Unchanged files are never
/// reported (only added lines are visited), and binary diffs have no added lines.
pub fn no_secrets(repos: &[RepoDiff], task: &str, history_files: &[PathBuf], timeout: Duration) -> anyhow::Result<Vec<Finding>> {
    let deadline = Instant::now() + timeout;
    let rules = secret_rules();
    let mut findings = Vec::new();
    let mut seen: BTreeSet<(String, String, usize, String, String)> = BTreeSet::new();
    for repo in repos {
        if deadline_hit(deadline) {
            bail!("timed out after {} s", timeout.as_secs());
        }
        let patterns = allow_patterns(repo).with_context(|| format!("repository {}", repo.repo))?;
        let wt = &repo.worktree;
        if !wt.is_dir() {
            bail!("no worktree for repository {} at {}", repo.repo, wt.display());
        }
        let from = own_base(repo);
        let diff = crate::project::git_raw(wt, &["--no-pager", "-c", "core.quotepath=false", "diff", "--no-color", "--no-ext-diff", "--unified=0", &format!("{from}..{}", repo.head)])
            .with_context(|| format!("cannot read the diff of repository {} ({from}..{})", repo.repo, repo.head))?;
        let mut local = Vec::new();
        added_lines(&diff, |file, line, text| {
            if let Some(m) = match_secret(text, &rules) {
                if !allowed(&patterns, m.secret, text) {
                    local.push(Finding::new(&repo.repo, file, line, m.rule, m.excerpt));
                }
            }
        });
        // Commit messages are part of what the task changed: a secret can hide in a commit
        // body even when no added source line contains it.
        if from != repo.head {
            let log = crate::project::git_raw(wt, &["--no-pager", "log", "--format=%H%x00%B%x00", &format!("{from}..{}", repo.head)])
                .with_context(|| format!("cannot read the commit messages of repository {}", repo.repo))?;
            let parts: Vec<&str> = log.split('\0').collect();
            for pair in parts.chunks(2) {
                if pair.len() < 2 {
                    continue;
                }
                let sha = pair[0].trim();
                if sha.is_empty() {
                    continue;
                }
                for (i, line) in pair[1].lines().enumerate() {
                    if let Some(m) = match_secret(line, &rules) {
                        if !allowed(&patterns, m.secret, line) {
                            local.push(Finding::new(&repo.repo, format!("commit {sha}"), i + 1, m.rule, m.excerpt));
                        }
                    }
                }
            }
        }
        for f in &local {
            let key = (f.repo.clone(), f.file.clone(), f.line, f.rule.clone(), f.excerpt.clone());
            if seen.insert(key) {
                findings.push(f.clone());
            }
        }
    }
    for file in history_files {
        if deadline_hit(deadline) {
            bail!("timed out after {} s", timeout.as_secs());
        }
        let repo = repo_for_path(repos, file);
        let patterns = match repo {
            Some(r) => allow_patterns(r)?,
            None => checkout_root(file).map(|root| allow_patterns_at(&root)).transpose()?.unwrap_or_default(),
        };
        let text = std::fs::read_to_string(file).with_context(|| format!("cannot read history file {}", file.display()))?;
        for (i, line) in text.lines().enumerate() {
            if let Some(m) = match_secret(line, &rules) {
                if !allowed(&patterns, m.secret, line) {
                    let f = Finding::new(repo.map(|r| r.repo.clone()).unwrap_or_else(|| "history".into()), file.to_string_lossy(), i + 1, m.rule, m.excerpt);
                    let key = (f.repo.clone(), f.file.clone(), f.line, f.rule.clone(), f.excerpt.clone());
                    if seen.insert(key) {
                        findings.push(f);
                    }
                }
            }
        }
    }
    let _ = task;
    Ok(findings)
}

/// Alias used by tests and callers that name the scan as an action.
pub fn scan_no_secrets(repos: &[RepoDiff], task: &str, history_files: &[PathBuf], timeout: Duration) -> anyhow::Result<Vec<Finding>> {
    no_secrets(repos, task, history_files, timeout)
}

pub struct CommentFamily {
    pub rule: &'static str,
    pub extensions: &'static [&'static str],
    pub markers: &'static [&'static str],
}

pub const COMMENT_FAMILIES: &[CommentFamily] = &[
    CommentFamily { rule: "comment.rs", extensions: &["rs"], markers: &["//", "/*"] },
    CommentFamily { rule: "comment.js", extensions: &["js", "ts", "tsx"], markers: &["//", "/*"] },
    CommentFamily { rule: "comment.hash", extensions: &["py", "sh", "bash", "toml"], markers: &["#"] },
];
pub const COMMENT_SHEBANG: &str = "#!";
pub const COMMENT_FIXTURE_MARKER: &str = "no-comments-test";

fn comment_family(path: &str) -> Option<&'static CommentFamily> {
    let extension = Path::new(path).extension().and_then(|e| e.to_str())?;
    COMMENT_FAMILIES.iter().find(|family| family.extensions.contains(&extension))
}

fn marked_as_comment_test_fixture(line: &str) -> bool {
    line.trim_end().ends_with(COMMENT_FIXTURE_MARKER)
}

fn shebang(line: usize, trimmed: &str) -> bool {
    line == 1 && trimmed.starts_with(COMMENT_SHEBANG)
}

fn comment_rule(path: &str, line: usize, text: &str) -> Option<&'static str> {
    let family = comment_family(path)?;
    if marked_as_comment_test_fixture(text) {
        return None;
    }
    let trimmed = text.trim_start();
    if !family.markers.iter().any(|marker| trimmed.starts_with(marker)) {
        return None;
    }
    if family.rule == "comment.hash" && shebang(line, trimmed) {
        return None;
    }
    Some(family.rule)
}

pub fn no_comments(repos: &[RepoDiff], timeout: Duration) -> anyhow::Result<Vec<Finding>> {
    let deadline = Instant::now() + timeout;
    let mut findings = Vec::new();
    let mut seen: BTreeSet<(String, String, usize, String, String)> = BTreeSet::new();
    for repo in repos {
        if deadline_hit(deadline) {
            bail!("timed out after {} s", timeout.as_secs());
        }
        let wt = &repo.worktree;
        if !wt.is_dir() {
            bail!("no worktree for repository {} at {}", repo.repo, wt.display());
        }
        let from = own_base(repo);
        let diff = crate::project::git_raw(wt, &["--no-pager", "-c", "core.quotepath=false", "diff", "--no-color", "--no-ext-diff", "--unified=0", &format!("{from}..{}", repo.head)])
            .with_context(|| format!("cannot read the diff of repository {} ({from}..{})", repo.repo, repo.head))?;
        let mut local = Vec::new();
        added_lines(&diff, |file, line, text| {
            if let Some(rule) = comment_rule(file, line, text) {
                local.push(Finding::new(&repo.repo, file, line, rule, text.trim()));
            }
        });
        for f in &local {
            let key = (f.repo.clone(), f.file.clone(), f.line, f.rule.clone(), f.excerpt.clone());
            if seen.insert(key) {
                findings.push(f.clone());
            }
        }
    }
    Ok(findings)
}

fn repo_for_path<'a>(repos: &'a [RepoDiff], file: &Path) -> Option<&'a RepoDiff> {
    repos.iter().find(|r| file.starts_with(&r.worktree))
}

/// Scan one text as if it were a file (the history path uses this too).
pub fn scan_text(repo: &str, file: &str, text: &str, allow: &[regex::Regex]) -> Vec<Finding> {
    let rules = secret_rules();
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if let Some(m) = match_secret(line, &rules) {
            if !allowed(allow, m.secret, line) {
                out.push(Finding::new(repo, file, i + 1, m.rule, m.excerpt));
            }
        }
    }
    out
}

/// Find the task's history file, when one exists, under the project's history location.
pub fn history_files(workspace: &Path, task: &str) -> Vec<PathBuf> {
    let Ok(loaded) = crate::project::load_workspace(workspace) else { return Vec::new() };
    let base = match crate::knowledge::history_path(&loaded) {
        crate::knowledge::HistoryPath::Knowledge { dir, .. } | crate::knowledge::HistoryPath::Local { dir } => dir,
    };
    let name = format!("{task}.md");
    let mut out = Vec::new();
    walk_files(&base, &mut |path| {
        if path.file_name().and_then(|n| n.to_str()) == Some(name.as_str()) {
            out.push(path.to_path_buf());
        }
    });
    out
}

fn walk_files(dir: &Path, visit: &mut impl FnMut(&Path)) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_files(&p, visit);
        } else if p.is_file() {
            visit(&p);
        }
    }
}

/// The parsed front matter of one Markdown file. Values are kept as written (quotes
/// removed); inline lists (`tags: [a, b]`) are in `lists`. Unknown keys are retained but
/// ignored by callers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrontMatter {
    pub values: BTreeMap<String, String>,
    pub lists: BTreeMap<String, Vec<String>>,
    /// The 1-based line each key was found on, for verification findings.
    pub lines: BTreeMap<String, usize>,
}

impl FrontMatter {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    fn line(&self, key: &str) -> usize {
        self.lines.get(key).copied().unwrap_or(1)
    }

    pub fn list(&self, key: &str) -> Option<&[String]> {
        self.lists.get(key).map(Vec::as_slice)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.values.contains_key(key) || self.lists.contains_key(key)
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.lists.is_empty()
    }
}

fn unquote(v: &str) -> &str {
    let v = v.trim();
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        &v[1..v.len() - 1]
    } else {
        v
    }
}

fn split_inline_list(v: &str) -> Option<Vec<String>> {
    let raw = v.trim();
    let inner = raw.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in inner.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                current.push(ch);
            }
            Some(_) => current.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                current.push(ch);
            }
            None if ch == ',' => {
                out.push(unquote(current.trim()).trim().to_owned());
                current.clear();
            }
            None => current.push(ch),
        }
    }
    out.push(unquote(current.trim()).trim().to_owned());
    Some(out)
}

/// Parse the small YAML front-matter shape sandbar uses. It is deliberately strict about
/// the delimiters (`---` on its own line, closed by `---` or `...`), accepts `key: value`
/// and inline lists `[a, b]`, strips quotes and comments, and ignores unknown keys. There
/// is no nesting and no multi-line value.
pub fn parse_front_matter(text: &str) -> Option<FrontMatter> {
    front_matter(text).map(|(m, _)| m)
}

fn front_matter(text: &str) -> Option<(FrontMatter, usize)> {
    let normalized = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = normalized.lines();
    let first = lines.next()?;
    if first.trim_end() != FRONTMATTER_DELIMITER {
        return None;
    }
    let mut fm = FrontMatter::default();
    for (i, line) in lines.enumerate() {
        if line.trim_end() == FRONTMATTER_DELIMITER || line.trim_end() == "..." {
            return Some((fm, i + 3));
        }
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let Some((k, v)) = raw.split_once(':') else {
            continue;
        };
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        let v = v.trim();
        if let Some(items) = split_inline_list(v) {
            fm.lines.insert(k.to_owned(), i + 2);
            fm.lists.insert(k.to_owned(), items);
            continue;
        }
        let mut v = v;
        if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
            v = &v[1..v.len() - 1];
        } else if let Some((before, _)) = v.split_once(" #") {
            v = before.trim();
        }
        fm.lines.insert(k.to_owned(), i + 2);
        fm.values.insert(k.to_owned(), v.to_owned());
    }
    None
}

pub const CATEGORIES: &[&str] = &["constitution", "spec", "design", "history", "role", "contract", "note"];
pub const STATUSES: &[&str] = &["draft", "discussion", "final", "retired"];
pub const HISTORY_STATUSES: &[&str] = &["completed", "canceled"];
pub const FRONTMATTER_REQUIRED: &[&str] = &["title", "category", "status", "updated"];
pub const FRONTMATTER_DATE: &str = "%Y-%m-%d";
pub const FRONTMATTER_DELIMITER: &str = "---";

/// Validate one Markdown file's front matter. Findings name the file and the key.
pub fn check_frontmatter(file: &str, text: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let Some((map, _end)) = front_matter(text) else {
        out.push(Finding::new("", file, 1, "frontmatter.missing", "no YAML front matter (--- ... ---)"));
        return out;
    };
    let required = FRONTMATTER_REQUIRED;
    for key in required {
        if !map.contains_key(key) {
            out.push(Finding::new("", file, 1, format!("frontmatter.missing.{key}"), format!("missing key {key}")));
        }
    }
    if let Some(title) = map.get("title") {
        if title.trim().is_empty() {
            out.push(Finding::new("", file, map.line("title"), "frontmatter.title", "title is empty"));
        }
    }
    let category = map.get("category").map(str::trim).unwrap_or("");
    if map.contains_key("category") && !CATEGORIES.contains(&category) {
        out.push(Finding::new("", file, map.line("category"), "frontmatter.category", format!("category {category:?} is not one of {}", CATEGORIES.join(", "))));
    }
    if map.contains_key("status") {
        let status = map.get("status").map(str::trim).unwrap_or("");
        let ok = if category == "history" { HISTORY_STATUSES.contains(&status) } else { STATUSES.contains(&status) };
        if !ok {
            let allowed = if category == "history" { HISTORY_STATUSES.join(", ") } else { STATUSES.join(", ") };
            out.push(Finding::new("", file, map.line("status"), "frontmatter.status", format!("status {status:?} is not one of {allowed} for category {category:?}")));
        }
    }
    if map.contains_key("updated") {
        let updated = map.get("updated").map(str::trim).unwrap_or("");
        let valid = updated.len() == 10 && chrono::NaiveDate::parse_from_str(updated, FRONTMATTER_DATE).is_ok();
        if !valid {
            out.push(Finding::new("", file, map.line("updated"), "frontmatter.updated", format!("updated {updated:?} is not a date YYYY-MM-DD")));
        }
    }
    out
}

/// `builtin.frontmatter`: scan every `.md` file under the project's `knowledges[]` paths.
pub fn frontmatter(workspace: &Path, timeout: Duration) -> anyhow::Result<Vec<Finding>> {
    let deadline = Instant::now() + timeout;
    let loaded = crate::project::load_workspace(workspace).map_err(|r| anyhow::anyhow!("the project file cannot be loaded: {r}"))?;
    let project_dir = loaded.dir_of("knowledges");
    let mut roots = Vec::new();
    for k in crate::knowledge::knowledge_roots(&loaded)? {
        if !k.dir.exists() {
            bail!("knowledge path for {:?} does not exist at {}", k.id, k.dir.display());
        }
        roots.push((k.id, k.dir));
    }
    let mut findings = Vec::new();
    for (id, root) in roots {
        if deadline_hit(deadline) {
            bail!("timed out after {} s", timeout.as_secs());
        }
        let mut files = Vec::new();
        if root.is_file() {
            files.push(root.clone());
        } else {
            walk_files(&root, &mut |path| {
                if path.extension().and_then(|e| e.to_str()) == Some("md") {
                    files.push(path.to_path_buf());
                }
            });
        }
        files.sort();
        for file in files {
            if deadline_hit(deadline) {
                bail!("timed out after {} s", timeout.as_secs());
            }
            let body = std::fs::read_to_string(&file).with_context(|| format!("cannot read knowledge file {}", file.display()))?;
            let shown = path_relative(&project_dir, &file);
            for mut f in check_frontmatter(&shown, &body) {
                f.repo = id.clone();
                findings.push(f);
            }
        }
    }
    Ok(findings)
}

/// Alias used by tests and callers that name the scan as an action.
pub fn scan_frontmatter(workspace: &Path, timeout: Duration) -> anyhow::Result<Vec<Finding>> {
    frontmatter(workspace, timeout)
}

fn not_run_here(suite: &HostSuite, host: &str) -> String {
    format!("not run here: {} {} (this host is {host}); the Mac gate runs them there", suite.what, suite.needs_the_mac)
}

pub fn run_host_suite(suite: &HostSuite, repo: Option<&RepoDiff>, cache: Option<&BuildCache>, timeout: Duration, stop: &CancellationToken) -> Report {
    if !cfg!(target_os = "macos") {
        return Report { verdict: "green".into(), findings: Vec::new(), error: None, note: Some(not_run_here(suite, std::env::consts::OS)), stopped: None };
    }
    let Some(repo) = repo else { return Report::cannot_run(format!("{}: no worktree to run in", suite.tool)) };
    let began = Instant::now();
    let _front_end_build = FrontEndBuild::start(suite, &repo.worktree);
    let wait = EARLIER_ATTEMPT_WAIT.min(timeout);
    let still_held = format!("an earlier attempt of this suite still held its build dir after {} s: that attempt's activity timed out or was killed, and its command did not end", attempt::secs(wait));
    let held = match attempt::hold_the_build_dir(suite, &repo.worktree, wait, stop) {
        Ok(Some(held)) => Some(held),
        Ok(None) if stop.is_cancelled() => None,
        Ok(None) => return attempt::not_run_without_the_build_dir(suite, still_held, &began),
        Err(e) => return attempt::not_run_without_the_build_dir(suite, format!("cannot take the hold on the build dir: {e:#}"), &began),
    };
    let mut reaped = held.as_ref().map(|_| attempt::reap_what_an_earlier_attempt_left(&attempt::tree_an_earlier_attempt_wrote_under(suite, &repo.worktree), LEFTOVER_GRACE, stop)).unwrap_or_default();
    if held.is_some() {
        attempt::clean_the_build_dir_an_earlier_attempt_left(suite, &repo.worktree, &mut reaped);
    }
    let report = attempt::noting_what_it_reaped(run_suite_again(suite, &repo.worktree, cache, timeout.saturating_sub(began.elapsed()), stop), &reaped);
    drop(_front_end_build);
    report
}

fn build_dirs_to_clean(suite: &HostSuite, worktree: &Path) -> Vec<PathBuf> {
    if std::env::var_os("SANDBAR_UI_TARGET_DIR").is_some() {
        return Vec::new();
    }
    let Some(dir) = suite.build_dir else { return Vec::new() };
    let path = worktree.join(dir);
    if path.starts_with(worktree) { vec![path] } else { Vec::new() }
}

pub const STOPPED_RUNS_AGAIN: usize = 1;
pub const UNMEASURED: &str = "unmeasured on this host: ";

pub fn run_suite_again(suite: &HostSuite, dir: &Path, cache: Option<&BuildCache>, timeout: Duration, stop: &CancellationToken) -> Report {
    let began = Instant::now();
    let mut stopped: Vec<Stopped> = Vec::new();
    let mut lost_server = crate::gate::LostServer::default();
    let lease = cache.filter(|c| c.wrapped()).and_then(sandbar_agent::build_cache::attach_lease);
    let run = loop {
        let left = timeout.saturating_sub(began.elapsed());
        if !stopped.is_empty() && left.is_zero() {
            return Report::stopped(stopped_note(suite, &stopped, "and its budget was spent, so it could not be run again"), stopped_last(&stopped));
        }
        let ran = match host_command(dir, suite.command, left, stop, cache) {
            Err(e) => match e.downcast::<Stopped>() {
                Ok(one) => {
                    stopped.push(one);
                    if stopped.len() > STOPPED_RUNS_AGAIN {
                        return Report::stopped(stopped_note(suite, &stopped, "and so was its next run"), stopped_last(&stopped));
                    }
                    continue;
                }
                Err(e) => break Err(e),
            },
            Ok(ran) => ran,
        };
        if ran.0 || !crate::gate::LostServer::due(&ran.1) {
            break Ok(ran);
        }
        if !lost_server.went_away(&crate::gate::daemon_named(cache), &ran.1, timeout.saturating_sub(began.elapsed())) {
            break Ok(ran);
        }
    };
    let last_output = run.as_ref().map(|ran| ran.1.as_str()).unwrap_or("").to_owned();
    let report = suite_report_after(suite, run, &stopped, cache, &lost_server, &last_output);
    drop(lease);
    report
}


#[cfg(test)]
fn suite_report(suite: &HostSuite, run: anyhow::Result<(bool, String, Value)>, stopped: &[Stopped], cache: Option<&BuildCache>) -> Report {
    suite_report_after(suite, run, stopped, cache, &crate::gate::LostServer::default(), "")
}

fn suite_report_after(suite: &HostSuite, run: anyhow::Result<(bool, String, Value)>, stopped: &[Stopped], cache: Option<&BuildCache>, lost_server: &crate::gate::LostServer, last_output: &str) -> Report {
    let before = stopped_before(stopped);
    let last = (!stopped.is_empty()).then(|| stopped_last(stopped));
    let (verdict, note, error) = match suite_result(suite, run, cache) {
        Ok(counted) => ("green", Some(format!("{counted};{before} {}", cache_note(cache))), None),
        Err(error) => ("red", None, Some(format!("{error}{before}"))),
    };
    let (note, error) = if !lost_server.lost() {
        (note, error)
    } else if let Some(note) = note {
        (Some(format!("{note}\n\n{}", lost_server.said().unwrap_or_default())), None)
    } else if let Some(error) = error {
        let (_, detail) = lost_server.red_receipt(crate::gate::parse_reds(last_output), &error, last_output);
        (None, Some(detail))
    } else {
        (note, error)
    };
    let note = note.map(|note| format!("{note}{}", sharing_sentence(cache)));
    Report { verdict: verdict.into(), findings: Vec::new(), error, note, stopped: last }
}

fn stopped_last(stopped: &[Stopped]) -> Stopped {
    stopped[stopped.len() - 1].clone()
}

fn stopped_before(stopped: &[Stopped]) -> String {
    if stopped.is_empty() {
        return String::new();
    }
    format!(
        "\nBefore this run, the suite was stopped from outside while it ran ({} time(s)), which is not a result of the code, and it was run again:\n{}\n",
        stopped.len(),
        stopped.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
    )
}

fn stopped_note(suite: &HostSuite, stopped: &[Stopped], why: &str) -> String {
    format!(
        "{}: stopped, not a result of the code: every run of it was stopped from outside while it ran ({}), and no test result was read. Run the item again.\n{}",
        suite.tool,
        why,
        stopped.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
    )
}

struct FrontEndBuild {
    hold: crate::housekeeping::Housekeeping,
    targets: Vec<PathBuf>,
}

impl FrontEndBuild {
    fn start(suite: &HostSuite, worktree: &Path) -> Option<Self> {
        let targets = build_dirs_to_clean(suite, worktree);
        (!targets.is_empty()).then(|| Self { hold: crate::housekeeping::Housekeeping::start(worktree), targets })
    }
}

impl Drop for FrontEndBuild {
    fn drop(&mut self) {
        self.hold.finish(&self.targets);
    }
}

fn suite_result(suite: &HostSuite, run: anyhow::Result<(bool, String, Value)>, cache: Option<&BuildCache>) -> Result<String, String> {
    let command = suite.command;
    match run {
        Ok((true, output, sweep)) => {
            let (passed, _, _) = test_counts(&output);
            if passed == 0 {
                return Err(format!("{}: `{command}` exited zero but ran no test", suite.tool));
            }
            Ok(format!("{}: {}{}{}", suite.suite, passed_ignored(&output), unmeasured(&output), sweep_sentence(&sweep)))
        }
        Ok((false, output, sweep)) => {
            let cause = cache_tempdir_cause(&output, cache);
            let output = crate::gate::keep_tail_bytes(&output, crate::gate::OUTPUT_TAIL_BYTES);
            let names = failing_test_names(&output);
            let tail = crate::gate::tail(&output, crate::gate::DETAIL_LINES);
            let why = if names.is_empty() { format!("`{command}` exited non-zero") } else { format!("`{command}` exited non-zero; failing: {}", names.join(", ")) };
            Err(format!("{}: {why}; last output:\n{tail}{}{}", suite.tool, cause_sentence(cause), sweep_sentence(&sweep)))
        }
        Err(e) => {
            let said = format!("{e:#}");
            let cause = cache_tempdir_cause(&said, cache);
            Err(format!("{}: {said}{}", suite.tool, cause_sentence(cause)))
        }
    }
}

fn sweep_sentence(sweep: &Value) -> String {
    sandbar_agent::sweep::sentence(sweep)
}

fn unmeasured(output: &str) -> String {
    let said: Vec<&str> = output.lines().map(str::trim).filter_map(|line| line.strip_prefix(UNMEASURED).map(str::trim)).filter(|said| !said.is_empty()).collect();
    if said.is_empty() {
        return String::new();
    }
    format!("; {UNMEASURED}{}", said.join("; "))
}

fn cause_sentence(cause: Option<String>) -> String {
    match cause {
        Some(cause) => format!("\n{cause}"),
        None => String::new(),
    }
}

fn cache_note(cache: Option<&BuildCache>) -> String {
    match cache {
        Some(cache) => format!("build cache: {}", cache.describe()),
        None => "build cache: no shared build cache was configured; built with plain rustc".to_owned(),
    }
}

fn sharing_sentence(cache: Option<&BuildCache>) -> String {
    let shared = cache.filter(|c| c.wrapped()).map(sandbar_agent::build_cache::sharing).unwrap_or_default();
    shared
}

pub const CACHE_TEMP_FAILURE: &str = "unable to make temporary file";

fn recorded_starter_tmpdir(cache: &BuildCache) -> String {
    let path = cache.dir().join(crate::build_cache::SERVER_STATE);
    let Ok(text) = std::fs::read_to_string(path) else { return "unrecorded".to_owned() };
    text.lines().find_map(|line| line.strip_prefix("tmpdir=")).map(str::to_owned).unwrap_or_else(|| "unrecorded".to_owned())
}

pub fn cache_tempdir_cause(output: &str, cache: Option<&BuildCache>) -> Option<String> {
    if !output.contains(CACHE_TEMP_FAILURE) {
        return None;
    }
    let Some(cache) = cache else {
        let tmpdir = std::env::var("TMPDIR").unwrap_or_else(|_| "unset".to_owned());
        return Some(format!(
            "`{CACHE_TEMP_FAILURE}` is the build's own temporary directory, not a cache daemon: no shared build cache was configured for this run, so TMPDIR {tmpdir} had to be writable then and is gone or not writable now. No test failed."
        ));
    };
    let socket = cache.socket().display().to_string();
    let pinned = cache.tmp().display().to_string();
    let starter = recorded_starter_tmpdir(cache);
    Some(format!(
        "`{CACHE_TEMP_FAILURE}` is the shared build cache's daemon, not the tree: the compiler it served ran with the daemon's own environment, fixed when another process started it (that process had TMPDIR {starter}), and the daemon's temporary directory (pinned to {pinned}) is gone or not writable now. No test failed. The next run of this item replaces a daemon whose pinned temporary directory is gone, when no measuring is attached to it; to clear it now, run `sccache --stop-server` with SCCACHE_SERVER_UDS={socket} and run the item again."
    ))
}

fn test_counts(output: &str) -> (usize, usize, usize) {
    let mut counts = (0, 0, 0);
    for line in output.lines().map(str::trim_start).filter(|line| line.starts_with("test result:")) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        for pair in fields.windows(2) {
            let Ok(n) = pair[0].parse::<usize>() else { continue };
            match pair[1] {
                "passed" | "passed;" => counts.0 += n,
                "failed" | "failed;" => counts.1 += n,
                "ignored" | "ignored;" => counts.2 += n,
                _ => {}
            }
        }
    }
    counts
}

fn passed_ignored(output: &str) -> String {
    let (passed, _, ignored) = test_counts(output);
    if ignored == 0 { format!("{passed} passed") } else { format!("{passed} passed, {ignored} ignored") }
}

/// The names `cargo test` prints for the tests that failed (`test name ... FAILED`), so a red
/// row names them the way a command verification's red names its failing tests.
fn failing_test_names(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("test ") else { continue };
        let Some((name, status)) = rest.split_once(" ... ") else { continue };
        if status.trim().starts_with("FAILED") && !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    }
    out
}

fn path_relative(base: &Path, path: &Path) -> String {
    path.strip_prefix(base).unwrap_or(path).to_string_lossy().into_owned()
}

pub fn run(tool: &str, repos: &[RepoDiff], task: &str, history_files: &[PathBuf], workspace: &Path, timeout: Duration, stop: &CancellationToken, cache: Option<&BuildCache>) -> Report {
    if let Some(suite) = host_suite(tool) {
        return run_host_suite(suite, repos.first(), cache, timeout, stop);
    }
    let result = match tool {
        NO_SECRETS => no_secrets(repos, task, history_files, timeout),
        NO_COMMENTS => no_comments(repos, timeout),
        FRONTMATTER => frontmatter(workspace, timeout),
        other => return Report::not_run(format!("{other}: {}", NOT_KNOWN)),
    };
    match result {
        Ok(f) => Report::from_findings(f),
        Err(e) => Report::cannot_run(format!("{tool}: {e:#}")),
    }
}

/// Alias for the named dispatch.
pub fn run_tool(tool: &str, repos: &[RepoDiff], task: &str, history_files: &[PathBuf], workspace: &Path, timeout: Duration, stop: &CancellationToken, cache: Option<&BuildCache>) -> Report {
    run(tool, repos, task, history_files, workspace, timeout, stop, cache)
}

fn quoted_list(values: &[&str]) -> String {
    values.iter().map(|v| format!("`{v}`")).collect::<Vec<_>>().join(", ")
}

pub fn comment_description(families: &[CommentFamily], shebang: &str, fixture: &str) -> String {
    let forms: Vec<String> = families
        .iter()
        .map(|family| {
            let extensions = family.extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(", ");
            let markers = family.markers.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(" or ");
            format!("{extensions}: a line whose first characters after the indent are {markers}")
        })
        .collect();
    format!(
        "Rejects a line this change adds that is a comment, chosen by the file's extension: {}. Two exceptions: a `{shebang}` line at the top of a file (a shebang) and a line that ends in `{fixture}` (the check's own test fixtures). Only lines the change adds are findings; a comment already in the tree is not one, and a file of any other extension is not read.",
        forms.join("; ")
    )
}

pub fn secret_description(patterns: &[(&str, &str)], words: &[&str], pairs: &[(&str, &str)], fixture: &str, allowlist: &str, min_len: usize, min_classes: usize, min_run: usize) -> String {
    let shapes: Vec<String> = patterns.iter().map(|(name, pattern)| format!("{name} (`{pattern}`)")).collect();
    let pair_list = pairs.iter().map(|(first, second)| format!("`{first} {second}`")).collect::<Vec<_>>().join(", ");
    format!(
        "Rejects an added line, a line of a commit message the task wrote or a line of the task's history file that carries a key: {}; or a value that looks like a key (at least {min_len} characters, no whitespace, {min_classes} character classes or more, a run of {min_run} key characters, not a word) assigned to a name that has one of {} as a whole word or snake/camel segment (`maxTokensField` and `tokenize` are names, not credentials), or the two segments {pair_list} in a row. A value that reads another name (`$VAR`, `%VAR%`, `process.env.X`, `config.api_key`, a call) is a reference, not a key. A line that ends in `{fixture}` is skipped by every rule, and a pattern in the repository's `{allowlist}` suppresses a match.",
        shapes.join(", "),
        quoted_list(words)
    )
}

pub fn frontmatter_description(required: &[&str], categories: &[&str], statuses: &[&str], history_statuses: &[&str], delimiter: &str, date: &str) -> String {
    format!(
        "Rejects a Markdown file under the project's `[[knowledges]]` paths that does not open with `{delimiter}` front matter carrying {} (an empty `title` counts as missing), or whose `category` is not one of {}, or whose `status` is not one of {} (for a file whose category is `history`: {}), or whose `updated` is not a date written as `{date}`.",
        quoted_list(required),
        quoted_list(categories),
        quoted_list(statuses),
        quoted_list(history_statuses)
    )
}

pub fn host_suite_description(suite: &str, command: &str, what: &str, needs_the_mac: &str) -> String {
    format!("Runs one suite on the host, in the task's worktree: `{command}` ({what}; suite {suite}). The item is red when the command exits non-zero or exits zero having run no test. A command that is stopped from outside while it runs is not a result of the code: the suite is run once more, and a receipt of it says stopped with the signal, the time and the last lines of its own log. On a host that is not the Mac the item is not run there and says so in a note on its row: {what} {needs_the_mac}.")
}

pub fn describe(tool: &str) -> Option<String> {
    if let Some(suite) = host_suite(tool) {
        return Some(host_suite_description(suite.suite, suite.command, suite.what, suite.needs_the_mac));
    }
    Some(match tool {
        NO_SECRETS => secret_description(SECRET_PATTERNS, SECRET_NAME_WORDS, SECRET_NAME_PAIRS, SECRET_FIXTURE_MARKER, SECRET_ALLOWLIST, SECRET_KEY_MIN_LEN, SECRET_KEY_MIN_CLASSES, SECRET_KEY_MIN_RUN),
        NO_COMMENTS => comment_description(COMMENT_FAMILIES, COMMENT_SHEBANG, COMMENT_FIXTURE_MARKER),
        FRONTMATTER => frontmatter_description(FRONTMATTER_REQUIRED, CATEGORIES, STATUSES, HISTORY_STATUSES, FRONTMATTER_DELIMITER, FRONTMATTER_DATE),
        _ => return None,
    })
}

pub fn description_sentences(description: &str) -> Vec<String> {
    description
        .split(". ")
        .map(|s| s.trim().trim_end_matches('.').trim().to_owned())
        .filter(|s| s.chars().count() >= 20)
        .collect()
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod gate_linker_tests;
