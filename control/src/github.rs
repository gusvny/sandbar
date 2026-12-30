use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};

pub const DELIVERY_MODES: [&str; 3] = ["off", "task-pr", "merge-pr"];
pub const GH_TIMEOUT: Duration = Duration::from_secs(30);
pub const TOKEN_FILE: &str = "github-token";

pub fn valid_delivery_mode(mode: &str) -> bool {
    DELIVERY_MODES.contains(&mode)
}

pub fn is_pr_delivery(mode: &str) -> bool {
    matches!(mode, "task-pr" | "merge-pr")
}

pub fn sandbar_home() -> PathBuf {
    std::env::var_os("SANDBAR_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(crate::cli::paths::Paths::detect)
}

pub fn token_path(home: &Path) -> PathBuf {
    home.join("secrets").join(TOKEN_FILE)
}

pub fn read_token(home: &Path) -> anyhow::Result<String> {
    let path = token_path(home);
    let raw = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            anyhow::anyhow!("GitHub personal access token not found at {}: write the PAT to that file (chmod 0600) before using a PR delivery bot", path.display())
        } else {
            anyhow::anyhow!("cannot read GitHub token file {}: {e}", path.display())
        }
    })?;
    let token = raw.trim();
    if token.is_empty() {
        bail!("GitHub token file {} is empty: write the PAT into it", path.display());
    }
    Ok(token.to_owned())
}

pub fn credential_helper_env() -> Vec<(String, String)> {
    vec![
        ("GIT_CONFIG_COUNT".to_owned(), "1".to_owned()),
        ("GIT_CONFIG_KEY_0".to_owned(), "credential.helper".to_owned()),
        ("GIT_CONFIG_VALUE_0".to_owned(), "!gh auth git-credential".to_owned()),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRemote {
    pub host: String,
    pub owner: String,
    pub repo: String,
}

impl RepoRemote {
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

fn clean_repo_part(part: &str) -> String {
    let p = part.trim_end_matches('/');
    p.strip_suffix(".git").unwrap_or(p).to_owned()
}

fn owner_repo_from_path(path: &str, default_owner: &str) -> anyhow::Result<(String, String)> {
    let parts: Vec<&str> = path.split('/').map(str::trim).filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        bail!("cannot derive owner/repo from repository path {path:?}");
    }
    let repo = clean_repo_part(parts[parts.len() - 1]);
    if repo.is_empty() {
        bail!("cannot derive repository name from {path:?}");
    }
    let owner = if parts.len() >= 2 { parts[parts.len() - 2].to_owned() } else { default_owner.to_owned() };
    Ok((owner, repo))
}

pub fn parse_remote_url(raw: &str) -> anyhow::Result<RepoRemote> {
    let url = raw.trim();
    if url.is_empty() {
        bail!("origin remote URL is empty");
    }
    for scheme in ["https://", "http://"] {
        if let Some(rest) = url.strip_prefix(scheme) {
            let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
            let host_part = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
            let host = host_part.split(':').next().unwrap_or(host_part).to_owned();
            if host.is_empty() {
                bail!("origin remote URL {url:?} has no host");
            }
            let (owner, repo) = owner_repo_from_path(path, "owner")?;
            return Ok(RepoRemote { host, owner, repo });
        }
    }
    if let Some(rest) = url.strip_prefix("ssh://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host_part = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
        let host = host_part.split(':').next().unwrap_or(host_part).to_owned();
        let (owner, repo) = owner_repo_from_path(path, "owner")?;
        if host.is_empty() {
            bail!("origin remote URL {url:?} has no ssh host");
        }
        return Ok(RepoRemote { host, owner, repo });
    }
    if let Some((left, right)) = url.split_once(':') {
        if !left.contains('/') && !right.is_empty() {
            let host_part = left.rsplit_once('@').map(|(_, h)| h).unwrap_or(left);
            let host = host_part.split(':').next().unwrap_or(host_part).to_owned();
            let (owner, repo) = owner_repo_from_path(right, "owner")?;
            if !host.is_empty() {
                return Ok(RepoRemote { host, owner, repo });
            }
        }
    }
    let path = url.strip_prefix("file://").unwrap_or(url);
    let (owner, repo) = owner_repo_from_path(path, "local")?;
    let host = std::env::var("GH_HOST").ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| "github.com".to_owned());
    Ok(RepoRemote { host, owner, repo })
}

pub fn origin_remote(repo_dir: &Path) -> anyhow::Result<RepoRemote> {
    let url = crate::project::git(repo_dir, &["remote", "get-url", "origin"]).map_err(|e| anyhow::anyhow!("cannot read origin remote URL in {}: {e:#}", repo_dir.display()))?;
    parse_remote_url(&url)
}

pub struct GhOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

pub fn run_command(dir: &Path, program: &str, args: &[&str], envs: &[(String, String)], timeout: Duration) -> anyhow::Result<GhOutput> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().with_context(|| format!("cannot start {program}"))?;
    let mut out_pipe = child.stdout.take().expect("stdout piped");
    let mut err_pipe = child.stderr.take().expect("stderr piped");
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out_pipe.read_to_end(&mut buf);
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err_pipe.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait().context("failed waiting for child process")? {
            break st;
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            let _ = out_thread.join();
            let _ = err_thread.join();
            bail!("{program} timed out after {}s and was killed", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let out_bytes = out_thread.join().unwrap_or_default();
    let err_bytes = err_thread.join().unwrap_or_default();
    Ok(GhOutput {
        status: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&err_bytes).into_owned(),
    })
}

pub struct GhClient {
    pub repo_dir: PathBuf,
    pub remote: RepoRemote,
    pub token: String,
}

impl GhClient {
    pub fn for_repo(home: &Path, repo_dir: &Path) -> anyhow::Result<Self> {
        let remote = origin_remote(repo_dir)?;
        let token = read_token(home)?;
        Ok(Self { repo_dir: repo_dir.to_path_buf(), remote, token })
    }

    pub fn with_token(repo_dir: &Path, remote: RepoRemote, token: String) -> Self {
        Self { repo_dir: repo_dir.to_path_buf(), remote, token }
    }

    fn base_env(&self) -> Vec<(String, String)> {
        vec![
            ("GH_TOKEN".to_owned(), self.token.clone()),
            ("GH_HOST".to_owned(), self.remote.host.clone()),
            ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
        ]
    }

    pub fn scrub(&self, s: &str) -> String {
        if self.token.is_empty() { s.to_owned() } else { s.replace(&self.token, "[redacted]") }
    }

    pub fn run_raw(&self, program: &str, args: &[&str], extra_env: &[(String, String)]) -> anyhow::Result<GhOutput> {
        let mut envs = self.base_env();
        envs.extend_from_slice(extra_env);
        run_command(&self.repo_dir, program, args, &envs, GH_TIMEOUT).map_err(|e| anyhow::anyhow!("{}", self.scrub(&format!("{e:#}"))))
    }

    pub fn gh(&self, args: &[&str]) -> anyhow::Result<String> {
        let out = self.run_raw("gh", args, &[])?;
        if out.status != 0 {
            bail!("gh {} failed (exit {}): {}", args.join(" "), out.status, self.scrub(out.stderr.trim()));
        }
        Ok(out.stdout)
    }

    pub fn gh_retry(&self, args: &[&str]) -> anyhow::Result<String> {
        const MAX_ATTEMPTS: usize = 4;
        let mut last_err = String::new();
        for attempt in 0..MAX_ATTEMPTS {
            let out = self.run_raw("gh", args, &[])?;
            if out.status == 0 {
                return Ok(out.stdout);
            }
            last_err = self.scrub(out.stderr.trim());
            if !retryable_gh_failure(&out.stderr, &out.stdout) || attempt + 1 == MAX_ATTEMPTS {
                bail!("gh {} failed (exit {}): {last_err}", args.join(" "), out.status);
            }
            let delay = retry_after_delay(&out.stderr, &out.stdout).unwrap_or_else(|| Duration::from_millis(250 * (1u64 << attempt)));
            std::thread::sleep(delay.min(Duration::from_secs(5)));
        }
        bail!("gh {} failed: {last_err}", args.join(" "))
    }

    pub fn remote_branch_sha(&self, branch: &str) -> anyhow::Result<Option<String>> {
        let extra = credential_helper_env();
        let out = self.run_raw("git", &["ls-remote", "origin", &format!("refs/heads/{branch}")], &extra)?;
        if out.status != 0 {
            bail!("git ls-remote for {branch} failed (exit {}): {}", out.status, self.scrub(out.stderr.trim()));
        }
        Ok(out.stdout.split_whitespace().next().map(str::to_owned).filter(|s| s.len() >= 7))
    }

    pub fn push_commit(&self, commit: &str, branch: &str) -> anyhow::Result<String> {
        anyhow::ensure!(commit.len() >= 7 && commit.chars().all(|c| c.is_ascii_hexdigit()), "invalid commit sha");
        anyhow::ensure!(branch.starts_with("pr-batch/") || branch.starts_with("task/"), "refusing to push PR delivery to non-PR branch {branch}");
        let extra = credential_helper_env();
        let out = self.run_raw("git", &["push", "origin", &format!("{commit}:refs/heads/{branch}")], &extra)?;
        if out.status != 0 {
            bail!("git push of pinned commit to {branch} failed: {}", self.scrub(out.stderr.trim()));
        }
        Ok(out.stdout)
    }

    pub fn delete_pr_branch(&self, branch: &str) -> anyhow::Result<String> {
        anyhow::ensure!(branch.starts_with("pr-batch/") || branch.starts_with("task/"), "refusing to delete non-PR branch {branch}");
        let extra = credential_helper_env();
        let out = self.run_raw("git", &["push", "origin", "--delete", branch], &extra)?;
        if out.status != 0 {
            bail!("git push --delete {branch} failed: {}", self.scrub(out.stderr.trim()));
        }
        Ok(out.stdout)
    }

    pub fn push_branch(&self, branch: &str) -> anyhow::Result<String> {
        let extra = credential_helper_env();
        let out = self.run_raw("git", &["push", "origin", &format!("{branch}:refs/heads/{branch}")], &extra)?;
        if out.status != 0 {
            let detail = self.scrub(out.stderr.trim());
            if detail.contains("non-fast-forward") || detail.contains("fetch first") || detail.contains("rejected") {
                bail!("push rejected non-fast-forward for {branch}: {detail}");
            }
            bail!("git push origin {branch} failed (exit {}): {detail}", out.status);
        }
        Ok(out.stdout)
    }
}

fn retryable_gh_failure(stderr: &str, stdout: &str) -> bool {
    let text = format!("{stderr}\n{stdout}").to_ascii_lowercase();
    ["http 429", "status 429", " 429 ", "too many requests", "rate limit", "http 500", "http 502", "http 503", "http 504", " 500 ", " 502 ", " 503 ", " 504 ", "timeout", "timed out", "connection reset", "connection refused", "could not resolve", "network is unreachable", "unexpected eof", "tls handshake"]
        .iter()
        .any(|pat| text.contains(pat))
}

fn retry_after_delay(stderr: &str, stdout: &str) -> Option<Duration> {
    for line in format!("{stderr}\n{stdout}").lines() {
        let l = line.trim().to_ascii_lowercase();
        if let Some(rest) = l.strip_prefix("retry-after:") {
            if let Ok(secs) = rest.trim().parse::<f64>() {
                return Some(Duration::from_millis((secs.max(0.0) * 1000.0) as u64));
            }
        }
    }
    None
}
