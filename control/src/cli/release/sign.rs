use std::ffi::OsStr;
use std::fmt::Display;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};

pub const IDENTITY_NAME: &str = "sandbar-local";
pub const APP_IDENTIFIER: &str = "dev.sandbar.app";
pub const CLI_IDENTIFIER: &str = "dev.sandbar.cli";
pub const UI_IDENTIFIER: &str = "dev.sandbar.ui";
pub const GATEWAY_IDENTIFIER: &str = "dev.sandbar.gateway";
pub const SIGNING_DIR: &str = "signing";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binary {
    pub name: &'static str,
    pub identifier: &'static str,
}

pub const BINARIES: [Binary; 4] = [
    Binary { name: "sandbar", identifier: CLI_IDENTIFIER },
    Binary { name: "sandbar-ui", identifier: UI_IDENTIFIER },
    Binary { name: super::APP_LAUNCHER, identifier: APP_IDENTIFIER },
    Binary { name: "sandbar-gateway", identifier: GATEWAY_IDENTIFIER },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signed {
    Signed,
    Already,
}

const KEYCHAIN_FILE: &str = "local.keychain-db";
const UNLOCK_FILE: &str = "local.keychain-db.password";
const PRIVATE_HOME: &str = "home";
const LOCK_FILE: &str = "lock";
const MAKING_DIR: &str = "making";
const SECURITY: &str = "/usr/bin/security";
const CODESIGN: &str = "/usr/bin/codesign";
const IDENTITY_DAYS: &str = "3650";
const TOOL_TIMEOUT: Duration = Duration::from_secs(60);
const SIGNING_TIMEOUT: Duration = Duration::from_secs(120);
const LOCK_WAIT: Duration = Duration::from_secs(120);
const WRONG_PASSWORD: &str = "passphrase you entered is not correct";

const MANUAL_STEPS: &str = "Sandbar writes no unsigned Sandbar.app and installs or selects no release it cannot sign. Do this once, by hand:
  1. Make sure this session can use keychains: in a terminal of your own session (not over ssh) run `security list-keychains`; it must answer at once, without a prompt.
  2. Make sure the signing directory named above is yours to write, or remove it (`rm -rf` on it): sandbar then makes a new identity on the next run, and macOS asks its privacy questions once more.
Then run `sandbar release shortcut` (or `sandbar release use <version>`, or the cut) again.";

pub fn manual(reason: impl Display) -> anyhow::Error {
    anyhow::Error::msg(format!("Sandbar.app is not signed: {reason}.\n{MANUAL_STEPS}"))
}

pub fn manual_binaries(reason: impl Display) -> anyhow::Error {
    anyhow::Error::msg(format!("A binary of the release is not signed: {reason}.\n{MANUAL_STEPS}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signing {
    pub root: PathBuf,
    pub codesign: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Made {
    Found,
    Created,
    Replaced(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub sha1: String,
    pub keychain: PathBuf,
    pub signing: Signing,
    pub made: Made,
}

impl Identity {
    pub fn notice(&self) -> Option<String> {
        match &self.made {
            Made::Found => None,
            Made::Created => Some(format!("made the code-signing identity {IDENTITY_NAME} in {}", self.keychain.display())),
            Made::Replaced(why) => Some(format!("made the code-signing identity {IDENTITY_NAME} afresh in {} ({why}); macOS asks its privacy questions once more", self.keychain.display())),
        }
    }
}

impl Signing {
    pub fn new(data_dir: &Path) -> Self {
        Self::at(data_dir.join(SIGNING_DIR))
    }

    pub fn at(root: PathBuf) -> Self {
        Self { root, codesign: PathBuf::from(CODESIGN) }
    }

    pub fn keychain(&self) -> PathBuf {
        self.root.join(KEYCHAIN_FILE)
    }

    pub fn unlock_file(&self) -> PathBuf {
        self.root.join(UNLOCK_FILE)
    }

    pub fn home(&self) -> PathBuf {
        self.root.join(PRIVATE_HOME)
    }

    fn lock_file(&self) -> PathBuf {
        self.root.join(LOCK_FILE)
    }

    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut cmd = Command::new(program);
        cmd.env("HOME", self.home()).env("CFFIXED_USER_HOME", self.home());
        cmd
    }

    pub(crate) fn security(&self, args: &[&str], what: &str) -> anyhow::Result<String> {
        let mut cmd = self.command(SECURITY);
        cmd.args(args);
        run(&mut cmd, what, TOOL_TIMEOUT)
    }
}

pub fn ensure_identity(s: &Signing) -> anyhow::Result<Identity> {
    let _sequential = Lock::take(s).map_err(|e| manual(format!("{}: {e:#}", s.root.display())))?;
    ensure_holding(s).map_err(|e| manual(format!("{}: {e:#}", s.root.display())))
}

pub fn existing_identity(s: &Signing) -> anyhow::Result<Option<Identity>> {
    if !s.keychain().is_file() {
        return Ok(None);
    }
    let _sequential = Lock::take(s).map_err(|e| manual(format!("{}: {e:#}", s.root.display())))?;
    existing_holding(s).map_err(|e| manual(format!("{}: {e:#}", s.root.display())))
}

fn ensure_holding(s: &Signing) -> anyhow::Result<Identity> {
    prepare(s)?;
    let keychain = s.keychain();
    if !keychain.is_file() {
        return create(s, Made::Created);
    }
    let Some(secret) = read_unlock_file(s)? else {
        return create(s, Made::Replaced("its password file is gone".to_owned()));
    };
    if !unlocks(s, &secret)? {
        return create(s, Made::Replaced("its password no longer opens it".to_owned()));
    }
    let (found, made) = match find_identity(s)? {
        Some(found) => (found, Made::Found),
        None => (import_identity(s, &secret)?, Made::Replaced(format!("its identity {IDENTITY_NAME} is gone"))),
    };
    allow_codesign(s, &secret)?;
    search_list(s)?;
    lock(s);
    Ok(Identity { name: found.0, sha1: found.1, keychain, signing: s.clone(), made })
}

fn existing_holding(s: &Signing) -> anyhow::Result<Option<Identity>> {
    let keychain = s.keychain();
    let Some(secret) = read_unlock_file(s)? else { return Ok(None) };
    if !unlocks(s, &secret)? {
        return Ok(None);
    }
    let found = find_identity(s)?;
    lock(s);
    Ok(found.map(|(name, sha1)| Identity { name, sha1, keychain: keychain.clone(), signing: s.clone(), made: Made::Found }))
}

pub(super) fn prepare(s: &Signing) -> anyhow::Result<()> {
    create_private(&s.root)?;
    create_private(&s.home().join("Library").join("Keychains"))?;
    create_private(&s.home().join("Library").join("Preferences"))?;
    Ok(())
}

fn create_private(dir: &Path) -> anyhow::Result<()> {
    std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).with_context(|| format!("cannot make {} private", dir.display()))
}

fn create(s: &Signing, made: Made) -> anyhow::Result<Identity> {
    let mut last = None;
    for attempt in 1..=3 {
        if attempt > 1 {
            std::thread::sleep(Duration::from_millis(500));
        }
        remove_keychain(s);
        match create_once(s, &made) {
            Ok(identity) => return Ok(identity),
            Err(e) => last = Some(e.context(format!("attempt {attempt}"))),
        }
    }
    remove_keychain(s);
    Err(last.unwrap_or_else(|| anyhow::anyhow!("cannot make the keychain")))
}

fn remove_keychain(s: &Signing) {
    let _ = std::fs::remove_file(s.keychain());
    let _ = std::fs::remove_file(s.unlock_file());
}

fn create_once(s: &Signing, made: &Made) -> anyhow::Result<Identity> {
    let secret = new_password();
    let keychain = s.keychain();
    let path = keychain.to_string_lossy().into_owned();
    search_list(s)?;
    s.security(&["create-keychain", "-p", &secret, &path], "security create-keychain")?;
    if !unlocks(s, &secret)? {
        bail!("the keychain just made does not open with its own password");
    }
    write_unlock_file(s, &secret)?;
    std::fs::set_permissions(&keychain, std::fs::Permissions::from_mode(0o600)).with_context(|| format!("cannot make {} private", keychain.display()))?;
    let (name, sha1) = import_identity(s, &secret)?;
    lock(s);
    Ok(Identity { name, sha1, keychain, signing: s.clone(), made: made.clone() })
}

fn import_identity(s: &Signing, secret: &str) -> anyhow::Result<(String, String)> {
    let making = Making::new(&s.root)?;
    let key = making.0.join("key.pem");
    let cert = making.0.join("cert.pem");
    let p12 = making.0.join("id.p12");
    let mut req = s.command("openssl");
    req.args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", IDENTITY_DAYS, "-subj"])
        .arg(format!("/CN={IDENTITY_NAME}"))
        .args(["-addext", "extendedKeyUsage=codeSigning", "-addext", "keyUsage=digitalSignature", "-keyout"])
        .arg(&key)
        .arg("-out")
        .arg(&cert);
    run(&mut req, "openssl req", TOOL_TIMEOUT)?;
    let p12_password = new_password();
    let mut export = s.command("openssl");
    export.args(["pkcs12", "-export", "-passout"]).arg(format!("pass:{p12_password}")).arg("-inkey").arg(&key).arg("-in").arg(&cert).arg("-out").arg(&p12);
    run(&mut export, "openssl pkcs12 -export", TOOL_TIMEOUT)?;
    let keychain = s.keychain().to_string_lossy().into_owned();
    let p12 = p12.to_string_lossy().into_owned();
    s.security(&["import", &p12, "-k", &keychain, "-P", &p12_password, "-T", CODESIGN], "security import")?;
    drop(making);
    allow_codesign(s, secret)?;
    find_identity(s)?.ok_or_else(|| anyhow::anyhow!("security does not list {IDENTITY_NAME} in {} after importing it", keychain))
}

fn allow_codesign(s: &Signing, secret: &str) -> anyhow::Result<()> {
    let keychain = s.keychain().to_string_lossy().into_owned();
    s.security(&["set-key-partition-list", "-S", "apple-tool:,apple:", "-s", "-k", secret, &keychain], "security set-key-partition-list").map(|_| ())
}

pub(super) fn find_identity(s: &Signing) -> anyhow::Result<Option<(String, String)>> {
    let keychain = s.keychain();
    let path = keychain.to_string_lossy().into_owned();
    let out = s.security(&["find-identity", "-p", "codesigning", &path], "security find-identity")?;
    Ok(parse_identities(&out, &keychain, s).into_iter().find(|identity| identity.name == IDENTITY_NAME).map(|identity| (identity.name, identity.sha1)))
}

pub fn parse_identities(said: &str, keychain: &Path, signing: &Signing) -> Vec<Identity> {
    let mut found: Vec<Identity> = Vec::new();
    for line in said.lines() {
        let Some((numbered, rest)) = line.trim().split_once(") ") else { continue };
        if numbered.is_empty() || !numbered.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let mut words = rest.splitn(2, ' ');
        let (Some(sha1), Some(rest)) = (words.next(), words.next()) else { continue };
        let Some(name) = rest.trim_start().strip_prefix('"').and_then(|quoted| quoted.split_once('"').map(|(name, _)| name)) else { continue };
        if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) || found.iter().any(|i| i.sha1 == sha1) {
            continue;
        }
        found.push(Identity { name: name.to_owned(), sha1: sha1.to_owned(), keychain: keychain.to_path_buf(), signing: signing.clone(), made: Made::Found });
    }
    found
}

fn unlocks(s: &Signing, secret: &str) -> anyhow::Result<bool> {
    let keychain = s.keychain().to_string_lossy().into_owned();
    let mut last = None;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
        match s.security(&["unlock-keychain", "-p", secret, &keychain], "security unlock-keychain") {
            Ok(_) => return Ok(true),
            Err(e) => last = Some(e),
        }
    }
    let last = last.unwrap_or_else(|| anyhow::anyhow!("security unlock-keychain did not answer"));
    if format!("{last:#}").contains(WRONG_PASSWORD) {
        return Ok(false);
    }
    Err(last)
}

pub(super) fn lock(s: &Signing) {
    let keychain = s.keychain().to_string_lossy().into_owned();
    let _ = s.security(&["lock-keychain", &keychain], "security lock-keychain");
}

fn search_list(s: &Signing) -> anyhow::Result<()> {
    let keychain = s.keychain();
    let listed = || -> anyhow::Result<Vec<PathBuf>> {
        let out = s.security(&["list-keychains", "-d", "user"], "security list-keychains")?;
        Ok(out.lines().map(str::trim).filter_map(|line| line.strip_prefix('"').and_then(|rest| rest.strip_suffix('"'))).map(PathBuf::from).collect())
    };
    let show = |listed: &[PathBuf]| listed.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
    let before = listed()?;
    if before.iter().any(|p| p != &keychain) {
        bail!("{} lists keychains sandbar did not make ({}), so sandbar changes no keychain list there", s.home().display(), show(&before));
    }
    if before.as_slice() == [keychain.clone()] {
        return Ok(());
    }
    let path = keychain.to_string_lossy().into_owned();
    s.security(&["list-keychains", "-d", "user", "-s", &path], "security list-keychains -s")?;
    let after = listed()?;
    if after.as_slice() != [keychain.clone()] {
        bail!("the keychain list of {} reads {} after sandbar set it to {}", s.home().display(), show(&after), keychain.display());
    }
    Ok(())
}

fn read_unlock_file(s: &Signing) -> anyhow::Result<Option<String>> {
    let path = s.unlock_file();
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text.trim().to_owned()).filter(|secret| !secret.is_empty())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn write_unlock_file(s: &Signing, secret: &str) -> anyhow::Result<()> {
    let path = s.unlock_file();
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).with_context(|| format!("cannot write {}", path.display()))?;
    std::io::Write::write_all(&mut file, secret.as_bytes()).with_context(|| format!("cannot write {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).with_context(|| format!("cannot make {} private", path.display()))
}

fn new_password() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    (0..32).map(|_| ALPHABET[rand::random::<usize>() % ALPHABET.len()] as char).collect()
}

struct Making(PathBuf);

impl Making {
    fn new(root: &Path) -> anyhow::Result<Self> {
        let path = root.join(format!("{MAKING_DIR}-{:016x}", rand::random::<u64>()));
        std::fs::DirBuilder::new().mode(0o700).create(&path).with_context(|| format!("cannot create a private directory {}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Lock {
    _held: File,
}

impl Lock {
    fn take(s: &Signing) -> anyhow::Result<Self> {
        create_private(&s.root)?;
        let file = OpenOptions::new().create(true).write(true).mode(0o600).open(s.lock_file()).with_context(|| format!("cannot open {}", s.lock_file().display()))?;
        let started = Instant::now();
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Self { _held: file });
            }
            if started.elapsed() >= LOCK_WAIT {
                bail!("another sandbar has held {} for {} s", s.lock_file().display(), LOCK_WAIT.as_secs());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

pub fn requirement_for(identifier: &str, identity: &Identity) -> String {
    format!("identifier \"{identifier}\" and certificate leaf = H\"{}\"", identity.sha1.to_lowercase())
}

pub fn signed_as(path: &Path, identifier: &str, identity: &Identity) -> bool {
    verify(path, &identity.signing).is_ok() && matches!(designated_requirement(path, &identity.signing), Ok(found) if found == requirement_for(identifier, identity))
}

pub fn sign_bundle(bundle: &Path, identity: &Identity) -> anyhow::Result<String> {
    unlocked(&identity.signing, &bundle.display().to_string(), || sign_unlocked(bundle, identity)).map_err(|e| manual(format!("{e:#}")))
}

pub fn sign_binaries(targets: &[(PathBuf, &'static str)], identity: &Identity) -> anyhow::Result<Vec<Signed>> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let names = targets.iter().map(|(path, _)| path.display().to_string()).collect::<Vec<_>>().join(", ");
    unlocked(&identity.signing, &names, || {
        let mut staged: Vec<Staged> = Vec::new();
        let statuses = targets.iter().map(|(path, identifier)| stage(path, identifier, identity, &mut staged)).collect::<anyhow::Result<Vec<_>>>()?;
        for copy in &mut staged {
            copy.replace()?;
        }
        Ok(statuses)
    })
    .map_err(|e| manual_binaries(format!("{e:#}")))
}

fn unlocked<T>(s: &Signing, what: &str, work: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    let out = (|| -> anyhow::Result<T> {
        let _sequential = Lock::take(s)?;
        let secret = read_unlock_file(s)?.ok_or_else(|| anyhow::anyhow!("{} is gone", s.unlock_file().display()))?;
        if !unlocks(s, &secret)? {
            bail!("the keychain {} no longer opens with {}", s.keychain().display(), s.unlock_file().display());
        }
        let out = work();
        lock(s);
        out
    })();
    out.map_err(|e| e.context(format!("cannot sign {what} with {IDENTITY_NAME} under {}", s.root.display())))
}

fn stage(path: &Path, identifier: &'static str, identity: &Identity, staged: &mut Vec<Staged>) -> anyhow::Result<Signed> {
    if signed_as(path, identifier, identity) {
        return Ok(Signed::Already);
    }
    let copy = Staged::of(path)?;
    codesign(&copy.path(), identifier, identity).with_context(|| format!("cannot sign {}", path.display()))?;
    verify(&copy.path(), &identity.signing)?;
    let requirement = designated_requirement(&copy.path(), &identity.signing)?;
    let expected = requirement_for(identifier, identity);
    if requirement != expected {
        bail!("{} is signed but its designated requirement is `{requirement}`, not `{expected}`", path.display());
    }
    staged.push(copy);
    Ok(Signed::Signed)
}

struct Staged {
    copy: Option<PathBuf>,
    target: PathBuf,
}

impl Staged {
    fn of(target: &Path) -> anyhow::Result<Self> {
        let name = target.file_name().unwrap_or_default().to_string_lossy();
        let copy = target.with_file_name(format!(".{name}.signing-{}", std::process::id()));
        let _ = std::fs::remove_file(&copy);
        std::fs::copy(target, &copy).with_context(|| format!("cannot copy {}", target.display()))?;
        Ok(Self { copy: Some(copy), target: target.to_path_buf() })
    }

    fn path(&self) -> PathBuf {
        self.copy.clone().unwrap_or_default()
    }

    fn replace(&mut self) -> anyhow::Result<()> {
        let copy = self.copy.take().context("the signed copy was already moved")?;
        std::fs::rename(&copy, &self.target).with_context(|| format!("cannot move the signed copy {} over {}", copy.display(), self.target.display()))
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(copy) = &self.copy {
            let _ = std::fs::remove_file(copy);
        }
    }
}

fn sign_unlocked(bundle: &Path, identity: &Identity) -> anyhow::Result<String> {
    codesign(bundle, APP_IDENTIFIER, identity)?;
    verify(bundle, &identity.signing)?;
    let requirement = designated_requirement(bundle, &identity.signing)?;
    let expected = requirement_for(APP_IDENTIFIER, identity);
    if requirement != expected {
        bail!("Sandbar.app is signed but its designated requirement is `{requirement}`, not `{expected}`");
    }
    Ok(requirement)
}

fn codesign(target: &Path, identifier: &str, identity: &Identity) -> anyhow::Result<String> {
    let s = &identity.signing;
    let mut cmd = s.command(&s.codesign);
    cmd.args(["--force", "--sign"]).arg(&identity.sha1).args(["--identifier", identifier, "--timestamp=none", "--keychain"]).arg(&identity.keychain).arg(target);
    run(&mut cmd, "codesign --sign", SIGNING_TIMEOUT)
}

pub fn verify(bundle: &Path, s: &Signing) -> anyhow::Result<()> {
    run(s.command(&s.codesign).args(["--verify", "--strict"]).arg(bundle), "codesign --verify --strict", TOOL_TIMEOUT).map(|_| ())
}

pub fn designated_requirement(path: &Path, s: &Signing) -> anyhow::Result<String> {
    let out = run(s.command(&s.codesign).args(["-d", "-r-"]).arg(path), "codesign -d -r-", TOOL_TIMEOUT)?;
    out.lines().map(str::trim).map(|line| line.strip_prefix("# ").unwrap_or(line)).find_map(|line| line.strip_prefix("designated => ")).map(ToOwned::to_owned).with_context(|| format!("codesign -d -r- printed no designated requirement for {}", path.display()))
}

fn stop(mut child: std::process::Child) {
    if child.kill().is_ok() {
        let _ = child.wait();
    }
}

pub(super) fn run(cmd: &mut Command, what: &str, timeout: Duration) -> anyhow::Result<String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let started = Instant::now();
    let mut child = cmd.spawn().with_context(|| format!("cannot start {what}"))?;
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| pipe.map(|mut pipe| std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    }));
    let stdout = read(child.stdout.take().map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>));
    let stderr = read(child.stderr.take().map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                stop(child);
                bail!("{what} did not finish within {} s; it may be waiting for a keychain prompt, which sandbar never answers", timeout.as_secs());
            }
            Err(e) => {
                stop(child);
                return Err(e).with_context(|| format!("cannot wait for {what}"));
            }
        }
    };
    let collect = |reader: Option<std::thread::JoinHandle<Vec<u8>>>| reader.and_then(|reader| reader.join().ok()).unwrap_or_default();
    let out = Output { status, stdout: collect(stdout), stderr: collect(stderr) };
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() {
        return Ok(said);
    }
    let last = said.trim().lines().last().unwrap_or("").trim();
    bail!("{what} exited {}: {last}", out.status.code().unwrap_or(-1))
}
