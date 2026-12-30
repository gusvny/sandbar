//! `sandbar release`: cut, install, select and inspect immutable releases.
//!
//! A release is a directory under `<home>/releases/<version>/`. It is built from the git tag
//! `v<version>` in a worktree under the cut cache, never from the development checkout, and
//! `MANIFEST.json` pins every file's sha256. `releases/current` is the only mutable part: it
//! names the release `sandbar up` starts. `up` without that file keeps its old behaviour.
//! `<home>/Sandbar.app` is a real macOS bundle for the Dock; its launcher reads
//! `releases/current` at every launch, so it keeps opening whichever release is selected.
//!
//! A cut is fast because it does not repeat the landing: it compiles into a persistent build
//! cache keyed by the toolchain (`<home>/cache/release/<key>/`), it trusts the landing gate's
//! green verification record for the tree it cuts instead of running `./verify.sh` again, and
//! it smokes the result (the binaries start, the front-end's event tests when a release-mode
//! build of them is cached, the selected release answers on its API with the model catalogue)
//! instead of re-running every suite. A tree landed without checks (`land-only`) has no such
//! record: `--gate` runs the gate once and keeps the tag's own record of it.
#![allow(unreachable_pub)]
use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cli::args::Args;
use crate::cli::paths::{self, Paths};
use crate::store::Store;

mod cut;
pub use cut::cut;
mod sign;
pub use sign::{APP_IDENTIFIER, BINARIES, Binary, CLI_IDENTIFIER, GATEWAY_IDENTIFIER, IDENTITY_NAME, Identity, Made, Signed, Signing, UI_IDENTIFIER};

pub const MANIFEST: &str = "MANIFEST.json";
/// The project item whose green row is the landing gate's evidence for a tree: `./verify.sh`,
/// which on the Mac also runs the front-end's event tests (the cut's smoke runs those again
/// when a release-mode build of them is cached).
pub const GATE_ITEM: &str = "control-tests";
pub const GATE_REPO: &str = "sandbar";
pub const NOTES: &str = "NOTES.md";
pub const RUNNER_IMAGE: &str = "runner-image.tar";
pub const PROJECT_FILE_FORMAT: u32 = 1;

/// The release carries the front-end's mark, so a shortcut can use the same icon.
pub const RELEASE_ICON: &str = "icon.icns";
/// The Dock shortcut: a real bundle whose launcher always follows `releases/current`.
pub const APP_BUNDLE: &str = "Sandbar.app";
pub const APP_BUNDLE_EXECUTABLE: &str = "sandbar";
pub const APP_BUNDLE_ICON: &str = "sandbar.icns";
pub const APP_LAUNCHER_MODE: u32 = 0o755;
pub const APP_LAUNCHER: &str = "sandbar-app";
pub const APP_HOME_FILE: &str = "sandbar-home";
/// `ui/assets/icon.icns` already exists and is what the front-end renders, so it is also the
/// fallback for a shortcut created before any release has an `icon.icns` of its own.
const EMBEDDED_ICON: &[u8] = include_bytes!("../../../ui/assets/icon.icns");

/// The manifest of one release. `files` maps a path relative to the release directory to
/// its sha256 (lower-case hex); `MANIFEST.json` itself is not in the map, since it cannot
/// contain its own hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub sandbar_commit: String,
    pub gateway_commit: String,
    pub built_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_image_tag: Option<String>,
    pub project_file_format: u32,
    pub files: BTreeMap<String, String>,
}

impl Manifest {
    pub fn new(version: impl Into<String>, sandbar_commit: impl Into<String>, gateway_commit: impl Into<String>, built_at: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            sandbar_commit: sandbar_commit.into(),
            gateway_commit: gateway_commit.into(),
            built_at: built_at.into(),
            runner_image_tag: None,
            project_file_format: PROJECT_FILE_FORMAT,
            files: BTreeMap::new(),
        }
    }

    /// Fill `files` from every regular file in `dir` except the manifest itself.
    pub fn hash_files(&mut self, dir: &Path) -> anyhow::Result<()> {
        self.files = hash_tree(dir)?;
        Ok(())
    }
}

/// An installed release, with its verified-on-read manifest.
#[derive(Debug, Clone)]
pub struct Release {
    pub version: String,
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl Release {
    pub fn binary(&self, name: &str) -> PathBuf {
        self.dir.join("bin").join(name)
    }

    /// Check a bundled binary against the manifest before it is started.
    pub fn verify_binary(&self, name: &str) -> anyhow::Result<PathBuf> {
        let path = self.binary(name);
        let rel = format!("bin/{name}");
        let expected = self.manifest.files.get(&rel).with_context(|| format!("release-invalid: {rel} is not listed in {MANIFEST} for release {}", self.version))?;
        if !path.is_file() {
            bail!("release-file-missing: {} (release {})", path.display(), self.version);
        }
        let actual = sha256_file(&path)?;
        if !actual.eq_ignore_ascii_case(expected) {
            bail!("release-hash-mismatch: {} has sha256 {actual}, expected {expected} (release {})", path.display(), self.version);
        }
        Ok(path)
    }
}

/// A version is exactly three dot-separated decimal numbers (X.Y.Z).
pub fn parse_version(version: &str) -> anyhow::Result<(u64, u64, u64)> {
    let ok = !version.is_empty() && version.split('.').count() == 3 && version.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    if !ok {
        bail!("release-version-malformed: {version:?} is not X.Y.Z (three decimal numbers)");
    }
    let mut it = version.split('.');
    let a = it.next().unwrap().parse::<u64>().context("release-version-malformed")?;
    let b = it.next().unwrap().parse::<u64>().context("release-version-malformed")?;
    let c = it.next().unwrap().parse::<u64>().context("release-version-malformed")?;
    Ok((a, b, c))
}

pub fn release_dir(p: &Paths, version: &str) -> PathBuf {
    p.releases().join(version)
}

/// The shortcut's fixed path under a data directory. It never carries a version, so putting
/// it in the Dock once is enough; selecting another release changes what it opens.
pub fn app_bundle_path(data_dir: &Path) -> PathBuf {
    data_dir.join(APP_BUNDLE)
}

pub fn info_plist() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>sandbar</string>
    <key>CFBundleDisplayName</key>
    <string>sandbar</string>
    <key>CFBundleIdentifier</key>
    <string>dev.sandbar.app</string>
    <key>CFBundleExecutable</key>
    <string>sandbar</string>
    <key>CFBundleIconFile</key>
    <string>sandbar</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
"#
}

pub fn is_mach_o(bytes: &[u8]) -> bool {
    matches!(
        bytes.get(..4),
        Some([0xce, 0xfa, 0xed, 0xfe])
            | Some([0xcf, 0xfa, 0xed, 0xfe])
            | Some([0xfe, 0xed, 0xfa, 0xce])
            | Some([0xfe, 0xed, 0xfa, 0xcf])
            | Some([0xca, 0xfe, 0xba, 0xbe])
            | Some([0xbe, 0xba, 0xfe, 0xca])
    )
}

/// The bundle layout as a pure function of the data directory and the selected version.
/// `current` picks the release whose `icon.icns` to prefer; the launcher itself never embeds
/// a version and reads `releases/current` at run time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    pub root: PathBuf,
    pub home: PathBuf,
    pub info_plist: &'static str,
    pub launcher: Vec<u8>,
    pub launcher_mode: u32,
    pub icon: Option<PathBuf>,
}

impl Shortcut {
    pub fn new(data_dir: &Path, current: Option<&str>, launcher: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(launcher).with_context(|| format!("cannot read the Sandbar.app executable {}", launcher.display()))?;
        if !is_mach_o(&bytes) {
            bail!("release-shortcut-launcher-not-mach-o: {} is not a Mach-O binary; Sandbar.app runs a real executable so macOS can sign it", launcher.display());
        }
        Ok(Self {
            root: app_bundle_path(data_dir),
            home: data_dir.to_path_buf(),
            info_plist: info_plist(),
            launcher: bytes,
            launcher_mode: APP_LAUNCHER_MODE,
            icon: current.map(|version| data_dir.join("releases").join(version).join(RELEASE_ICON)),
        })
    }

    pub fn executable(&self) -> PathBuf {
        self.root.join("Contents").join("MacOS").join(APP_BUNDLE_EXECUTABLE)
    }

    pub fn home_file(&self) -> PathBuf {
        self.root.join("Contents").join("Resources").join(APP_HOME_FILE)
    }

    pub fn icon_file(&self) -> PathBuf {
        self.root.join("Contents").join("Resources").join(APP_BUNDLE_ICON)
    }

    fn write_at(&self, root: &Path) -> anyhow::Result<()> {
        let contents = root.join("Contents");
        write_mode(&contents.join("Info.plist"), self.info_plist.as_bytes(), 0o644)?;
        let icon = match self.icon.as_deref().filter(|path| path.is_file()) {
            Some(path) => std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?,
            None => EMBEDDED_ICON.to_vec(),
        };
        write_mode(&contents.join("Resources").join(APP_BUNDLE_ICON), &icon, 0o644)?;
        write_mode(&contents.join("Resources").join(APP_HOME_FILE), self.home.to_string_lossy().as_bytes(), 0o644)?;
        write_mode(&contents.join("MacOS").join(APP_BUNDLE_EXECUTABLE), &self.launcher, self.launcher_mode)?;
        Ok(())
    }
}

fn write_mode(path: &Path, bytes: &[u8], mode: u32) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    std::fs::write(path, bytes).with_context(|| format!("cannot write {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).with_context(|| format!("cannot set mode {mode:o} on {}", path.display()))?;
    Ok(())
}

pub fn launcher_binary(p: &Paths, current: Option<&str>) -> anyhow::Result<PathBuf> {
    if let Some(path) = current.map(|version| release_dir(p, version).join("bin").join(APP_LAUNCHER)).filter(|path| path.is_file()) {
        return Ok(path);
    }
    if let Some(path) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join(APP_LAUNCHER))).filter(|path| path.is_file()) {
        return Ok(path);
    }
    bail!("release-shortcut-launcher-missing: neither the selected release nor this sandbar carries {APP_LAUNCHER}, the Sandbar.app executable; run `sandbar release shortcut` from a release that carries it")
}

pub fn signing_identity(p: &Paths) -> anyhow::Result<Identity> {
    let identity = sign::ensure_identity(&Signing::new(&p.home))?;
    if let Some(notice) = identity.notice() {
        eprintln!("release: {notice}");
    }
    Ok(identity)
}

pub fn write_signed_shortcut_at(p: &Paths, current: Option<&str>, signing: &Signing) -> anyhow::Result<PathBuf> {
    let identity = sign::ensure_identity(signing)?;
    if let Some(notice) = identity.notice() {
        eprintln!("release: {notice}");
    }
    write_shortcut(p, current, &identity)
}

pub fn write_shortcut(p: &Paths, current: Option<&str>, identity: &Identity) -> anyhow::Result<PathBuf> {
    let launcher = launcher_binary(p, current)?;
    write_shortcut_from(p, current, &launcher, identity)
}

pub fn write_shortcut_from(p: &Paths, current: Option<&str>, launcher: &Path, identity: &Identity) -> anyhow::Result<PathBuf> {
    let shortcut = Shortcut::new(&p.home, current, launcher)?;
    let staging = shortcut.root.with_file_name(format!(".{APP_BUNDLE}.staging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let outcome = shortcut.write_at(&staging).and_then(|()| sign::sign_bundle(&staging, identity)).and_then(|requirement| swap_in(&staging, &shortcut.root).map(|()| requirement));
    if outcome.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    outcome?;
    Ok(shortcut.root)
}

fn swap_in(staging: &Path, root: &Path) -> anyhow::Result<()> {
    let previous = root.with_file_name(format!(".{APP_BUNDLE}.previous-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&previous);
    let replaced = match std::fs::rename(root, &previous) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e).with_context(|| format!("cannot move the old {} aside", root.display())),
    };
    if let Err(e) = std::fs::rename(staging, root) {
        if replaced {
            let _ = std::fs::rename(&previous, root);
        }
        return Err(e).with_context(|| format!("cannot move the new bundle into place at {}", root.display()));
    }
    if replaced {
        let _ = std::fs::remove_dir_all(&previous);
    }
    Ok(())
}


/// The versions installed under `<home>/releases/`, oldest first. Names that are not
/// versions (or dot-directories such as `.staging-*`) are ignored.
pub fn release_versions(p: &Paths) -> anyhow::Result<Vec<String>> {
    let dir = p.releases();
    let Ok(rd) = std::fs::read_dir(&dir) else { return Ok(Vec::new()); };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !e.path().is_dir() || parse_version(&name).is_err() {
            continue;
        }
        out.push(name);
    }
    out.sort_by_key(|v| parse_version(v).unwrap_or((u64::MAX, u64::MAX, u64::MAX)));
    Ok(out)
}

pub fn read_manifest(dir: &Path) -> anyhow::Result<Manifest> {
    let path = dir.join(MANIFEST);
    let text = std::fs::read_to_string(&path).with_context(|| format!("release-manifest-missing: cannot read {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("release-manifest-invalid: cannot parse {}", path.display()))
}

pub fn write_manifest(dir: &Path, manifest: &Manifest) -> anyhow::Result<()> {
    let path = dir.join(MANIFEST);
    let tmp = dir.join(format!(".{MANIFEST}.tmp-{}", std::process::id()));
    let bytes = serde_json::to_vec_pretty(manifest).context("cannot encode the release manifest")?;
    std::fs::write(&tmp, bytes).with_context(|| format!("cannot write {}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("cannot write {}", path.display()));
    }
    Ok(())
}

/// Verify every file listed in `<dir>/MANIFEST.json` against its sha256.
pub fn verify_release(dir: &Path) -> anyhow::Result<Manifest> {
    let manifest = read_manifest(dir)?;
    for (rel, expected) in &manifest.files {
        if rel.is_empty() || Path::new(rel).is_absolute() || Path::new(rel).components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            bail!("release-manifest-invalid: unsafe path {rel:?} in {MANIFEST}");
        }
        let path = dir.join(rel);
        if !path.is_file() {
            bail!("release-file-missing: {} (listed in {MANIFEST})", path.display());
        }
        let actual = sha256_file(&path)?;
        if !actual.eq_ignore_ascii_case(expected) {
            bail!("release-hash-mismatch: {} has sha256 {actual}, expected {expected}", path.display());
        }
    }
    Ok(manifest)
}

pub fn load_release(p: &Paths, version: &str) -> anyhow::Result<Release> {
    let dir = release_dir(p, version);
    if !dir.is_dir() {
        bail!("release-not-installed: release {version} is not in {}", p.releases().display());
    }
    let manifest = read_manifest(&dir)?;
    if manifest.version != version {
        bail!("release-manifest-invalid: {} names version {:?}, not {version:?}", dir.join(MANIFEST).display(), manifest.version);
    }
    Ok(Release { version: version.to_owned(), dir, manifest })
}

/// The selected release, if `releases/current` names an installed one.
pub fn selected(p: &Paths) -> anyhow::Result<Option<Release>> {
    match read_current(p)? {
        None => Ok(None),
        Some(v) => load_release(p, &v).map(Some),
    }
}

pub fn read_current(p: &Paths) -> anyhow::Result<Option<String>> {
    let path = p.releases_current();
    match std::fs::read_to_string(&path) {
        Ok(t) => {
            let t = t.trim();
            Ok((!t.is_empty()).then(|| t.to_owned()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("release-current-unreadable: {}", path.display())),
    }
}

/// Write `releases/current` atomically: a temporary file in the same directory, then rename.
pub fn write_current(p: &Paths, version: &str) -> anyhow::Result<()> {
    let dir = p.releases();
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let path = p.releases_current();
    let tmp = dir.join(format!(".current.tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(&tmp, format!("{version}\n")).with_context(|| format!("release-current-write-failed: cannot write {}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("release-current-write-failed: cannot rename {} to {}", tmp.display(), path.display()));
    }
    Ok(())
}

fn is_installed(p: &Paths, version: &str) -> bool {
    release_dir(p, version).is_dir()
}

fn use_release_at(p: &Paths, version: &str, identity: &Identity) -> anyhow::Result<()> {
    require_installed(p, version)?;
    sign_selected(p, version, identity)?;
    select_release(p, version)?;
    write_shortcut(p, Some(version), identity)?;
    Ok(())
}

pub fn sign_release(release: &Release, identity: &Identity) -> anyhow::Result<Vec<String>> {
    let mut targets: Vec<(PathBuf, &'static str)> = Vec::new();
    let mut binaries: Vec<&Binary> = Vec::new();
    for binary in &BINARIES {
        let path = release.binary(binary.name);
        if !path.is_file() {
            continue;
        }
        if !sign::signed_as(&path, binary.identifier, identity) {
            release.verify_binary(binary.name)?;
        }
        targets.push((path, binary.identifier));
        binaries.push(binary);
    }
    let statuses = sign::sign_binaries(&targets, identity)?;
    let mut manifest = release.manifest.clone();
    let mut repinned = false;
    let mut lines = Vec::new();
    for (((path, identifier), status), binary) in targets.iter().zip(statuses).zip(&binaries) {
        let rel = format!("bin/{}", binary.name);
        let digest = sha256_file(path)?;
        if manifest.files.get(&rel) != Some(&digest) {
            manifest.files.insert(rel.clone(), digest);
            repinned = true;
        }
        if status == Signed::Signed {
            lines.push(format!("signed {rel} as {identifier}"));
        }
    }
    if repinned {
        write_manifest(&release.dir, &manifest)?;
    }
    Ok(lines)
}

fn sign_selected(p: &Paths, version: &str, identity: &Identity) -> anyhow::Result<()> {
    for line in sign_release(&load_release(p, version)?, identity)? {
        eprintln!("release: {line}");
    }
    Ok(())
}

fn select_release(p: &Paths, version: &str) -> anyhow::Result<()> {
    require_installed(p, version)?;
    write_current(p, version)
}

fn require_installed(p: &Paths, version: &str) -> anyhow::Result<()> {
    parse_version(version)?;
    if !is_installed(p, version) {
        bail!("release-unknown: release {version} is not installed under {}", p.releases().display());
    }
    Ok(())
}

pub fn use_release(a: &Args) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let Some(version) = a.pos(0) else { bail!("usage: sandbar release use <version>") };
    let p = Paths::new()?;
    let identity = signing_identity(&p)?;
    use_release_at(&p, version, &identity)?;
    println!("release {version} selected; it takes effect at the next `sandbar up`.");
    Ok(())
}

pub fn shortcut(a: &Args) -> anyhow::Result<()> {
    a.check(&["open"], &[])?;
    let p = Paths::new()?;
    let identity = signing_identity(&p)?;
    let current = read_current(&p)?;
    if let Some(version) = current.as_deref() {
        sign_selected(&p, version, &identity)?;
    }
    let bundle = write_shortcut(&p, current.as_deref(), &identity)?;
    println!("Dock: {}", bundle.display());
    if a.has("open") {
        let status = Command::new("open").arg(&bundle).status().with_context(|| format!("cannot run open {}", bundle.display()))?;
        if !status.success() {
            bail!("release-shortcut-open-failed: open {} exited {}", bundle.display(), status.code().unwrap_or(-1));
        }
    }
    Ok(())
}

pub fn sign_identity(a: &Args) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let p = Paths::new()?;
    let identity = signing_identity(&p)?;
    match &identity.made {
        Made::Found => println!("code-signing identity {IDENTITY_NAME} ({}) is in {}", identity.sha1, identity.keychain.display()),
        Made::Created => println!("code-signing identity {IDENTITY_NAME} ({}) made in {}; macOS asks its privacy questions once, then keeps the answers across releases", identity.sha1, identity.keychain.display()),
        Made::Replaced(why) => println!("code-signing identity {IDENTITY_NAME} ({}) made afresh in {} ({why}); macOS asks its privacy questions once more, then keeps the answers across releases", identity.sha1, identity.keychain.display()),
    }
    Ok(())
}

pub fn list(a: &Args) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let p = Paths::new()?;
    let current = read_current(&p)?;
    for version in release_versions(&p)? {
        let dir = release_dir(&p, &version);
        let mark = if current.as_deref() == Some(version.as_str()) { "current" } else { "-" };
        match read_manifest(&dir) {
            Ok(m) => println!("{:<12} {:<24} {}  {}", version, m.built_at, m.sandbar_commit, mark),
            Err(_) => println!("{:<12} {:<24} {}  {}", version, "-", "-", mark),
        }
    }
    if let Some(c) = current {
        if !is_installed(&p, &c) {
            println!("current release {c} is not installed");
        }
    }
    let bundle = app_bundle_path(&p.home);
    if bundle.is_dir() {
        println!("Dock: {}", bundle.display());
    }
    Ok(())
}

pub fn notes(a: &Args) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let Some(version) = a.pos(0) else { bail!("usage: sandbar release notes <version>") };
    parse_version(version)?;
    let p = Paths::new()?;
    let path = release_dir(&p, version).join(NOTES);
    let text = std::fs::read_to_string(&path).with_context(|| format!("release-not-found: cannot read {} for release {version}", path.display()))?;
    print!("{text}");
    if !text.ends_with('\n') {
        println!();
    }
    Ok(())
}

pub fn install(a: &Args) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let Some(src) = a.pos(0) else { bail!("usage: sandbar release install <dir>") };
    let src = PathBuf::from(src);
    let manifest = verify_release(&src)?;
    parse_version(&manifest.version)?;
    let p = Paths::new()?;
    let target = release_dir(&p, &manifest.version);
    if target.exists() {
        bail!("release-exists: release {} already exists at {}", manifest.version, target.display());
    }
    std::fs::create_dir_all(p.releases()).with_context(|| format!("cannot create {}", p.releases().display()))?;
    if src == target {
        bail!("release-exists: {} is already the release directory", src.display());
    }
    move_dir(&src, &target).with_context(|| format!("release-install-failed: cannot move {} to {}", src.display(), target.display()))?;
    println!("release {} installed at {}", manifest.version, target.display());
    Ok(())
}

/// Move a directory, falling back to copy + remove when the two paths are on different
/// filesystems (a release installed from a USB stick, for example).
fn move_dir(src: &Path, dst: &Path) -> anyhow::Result<()> {
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            copy_dir(src, dst)?;
            std::fs::remove_dir_all(src)?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn copy_dir(src: &Path, dst: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let from = e.path();
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Build the release notes: a title, one raw subject per ticket commit, and, for the first
/// release, the fact that there is no previous tag.
pub fn notes_text(version: &str, previous: Option<&str>, subjects: &[String]) -> String {
    let mut s = format!("# sandbar {version}\n\n");
    if previous.is_none() {
        s.push_str("There is no previous tag; this is the first release.\n");
        if !subjects.is_empty() {
            s.push('\n');
        }
    }
    for subject in subjects.iter().filter(|s| s.starts_with("ticket ")) {
        s.push_str(subject);
        s.push('\n');
    }
    s
}

/// The phases a cut walks through. Each line a cut prints is one of these with the seconds
/// since it started, so a slow cut says where: the checkout, the build, the packaging of the
/// release directory and the smoke run after it is installed (`release use` is part of the
/// smoke, so packaging comes before it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Checkout,
    Build,
    Package,
    Smoke,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Checkout => "checkout",
            Phase::Build => "build",
            Phase::Package => "package",
            Phase::Smoke => "smoke",
        }
    }
}

/// The one line a phase prints: `[release] build 62s` (seconds since the cut started).
pub fn phase_line(phase: Phase, elapsed_s: u64) -> String {
    format!("[release] {} {elapsed_s}s", phase.name())
}

/// A cut's clock, started once before the first phase.
pub struct CutClock(Instant);

impl CutClock {
    pub fn start() -> Self {
        Self(Instant::now())
    }

    pub fn seconds(&self) -> u64 {
        self.0.elapsed().as_secs()
    }

    /// Say which phase the cut is entering, and how long it has taken to get here.
    pub fn say(&self, phase: Phase) {
        eprintln!("{}", phase_line(phase, self.seconds()));
    }
}

/// A cut's persistent build cache: `<home>/cache/release/<toolchain key>/`. The target
/// directories live there instead of in the worktree, so a cut that changes little compiles
/// little — and the same cache is what `./verify.sh` tests against (see the module comment).
/// A target directory, not sccache: cargo's own cache also keeps the link step, the build
/// scripts and the test binaries, it needs no extra program on the machine, and `verify.sh`
/// can share it through `CARGO_TARGET_DIR`, which sccache could not do (it still needs a
/// target directory, and the compile wrapper is a second toolchain the runner does not have).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildCache {
    pub root: PathBuf,
    pub key: String,
}

impl BuildCache {
    /// A target directory per build unit: the repository workspace, and the gateway's own.
    pub fn target(&self, unit: &str) -> PathBuf {
        self.root.join(unit).join("target")
    }

    /// The front-end is a workspace of its own (GPUI cannot build where the workspace's
    /// tests run), so its target directory is its own too.
    pub fn ui_target(&self) -> PathBuf {
        self.target("ui")
    }

    /// The checkout every cut builds from: the same path each time, because cargo keys an
    /// artifact on the package's path as well as on its content — a fresh temporary worktree
    /// would make every cut a full rebuild.
    pub fn checkout(&self) -> PathBuf {
        self.root.join("src/sandbar")
    }
}

/// The cache key: the toolchain, so an artifact built by another rustc is never reused (and
/// a machine that updates rustc gets its own cache rather than a stale one).
pub fn toolchain_key() -> anyhow::Result<String> {
    let rustc = output_of("rustc", &["-vV"])?;
    let cargo = output_of("cargo", &["-V"])?;
    Ok(cache_key_for(&format!("{rustc}\n{cargo}")))
}

/// The key for a given toolchain description (the tests use it directly).
pub fn cache_key_for(toolchain: &str) -> String {
    let mut h = Sha256::new();
    h.update(toolchain.trim().as_bytes());
    h.finish().chars().take(16).collect()
}

pub fn build_cache(home: &Path) -> anyhow::Result<BuildCache> {
    let key = toolchain_key()?;
    Ok(BuildCache { root: home.join("cache").join("release").join(&key), key })
}

fn output_of(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new(program).args(args).output().with_context(|| format!("release-build-failed: cannot run {program} {} (a cut needs the toolchain on PATH)", args.join(" ")))?;
    if !out.status.success() {
        bail!("release-build-failed: {program} {} exited {}", args.join(" "), out.status.code().unwrap_or(-1));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What a cut trusts instead of running the gate again: a green record for the tree it is
/// about to tag. Written by the landing gate (the control plane's ledger) or, for a tree
/// landed without checks, by the cut's own `--gate` run (the tag's own record).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyRecord {
    pub tree: String,
    pub item: String,
    pub repo: String,
    /// A person-readable sentence: who ran what, and when.
    pub source: String,
    pub at: String,
}

/// A tag's own record of a gate run, kept under `<home>/releases/records/<tag>.json`. It is
/// written when a cut had to run the gate itself (`--gate`, for a tree landed without checks)
/// and refreshed by every green cut, so a second attempt at the same tag trusts it instead of
/// running anything again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TagRecord {
    pub tag: String,
    pub version: String,
    pub commit: String,
    pub tree: String,
    pub at: String,
    pub verdict: String,
    pub item: String,
    pub repo: String,
    /// `gate` when the cut ran `./verify.sh` itself; `landing` when it was copied from the
    /// ledger for the same tree.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_elapsed_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smoke: Option<String>,
}

pub fn records_dir(p: &Paths) -> PathBuf {
    p.releases().join("records")
}

pub fn tag_record_path(p: &Paths, tag: &str) -> PathBuf {
    records_dir(p).join(format!("{tag}.json"))
}

pub fn read_tag_record(p: &Paths, tag: &str) -> Option<TagRecord> {
    let text = std::fs::read_to_string(tag_record_path(p, tag)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_tag_record(p: &Paths, record: &TagRecord) -> anyhow::Result<()> {
    let path = tag_record_path(p, &record.tag);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    let bytes = serde_json::to_vec_pretty(record).context("cannot encode the tag's verify record")?;
    std::fs::write(&tmp, bytes).with_context(|| format!("cannot write {}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("cannot write {}", path.display()));
    }
    Ok(())
}

/// The tree of a commit (`git rev-parse <rev>^{tree}`).
pub fn tree_of(dir: &Path, rev: &str) -> anyhow::Result<String> {
    Ok(git(dir, &["rev-parse", &format!("{rev}^{{tree}}")])?.trim().to_owned())
}

/// Refuse unless the commit's tree carries a green record: the landing gate's green row for
/// that tree in the control plane's ledger (`<home>/sandbar.db`), else the tag's own record.
/// The tree is the record's own key, so a commit that moved main's HEAD is not covered by an
/// older landing's row.
pub fn verified_tree(home: &Path, root: &Path, commit: &str, tag: &str) -> anyhow::Result<VerifyRecord> {
    let tree = tree_of(root, commit)?;
    let store = Store::open_read_only(home)?;
    let rows = store.green_verifications_on_tree(GATE_ITEM, GATE_REPO, &tree)?;
    if let Some(row) = rows.first() {
        return Ok(VerifyRecord {
            tree,
            item: GATE_ITEM.to_owned(),
            repo: GATE_REPO.to_owned(),
            source: format!("the landing gate's green {GATE_ITEM} row for task {} at {}", row.task_id, row.started_at),
            at: row.started_at.clone(),
        });
    }
    let p = Paths { home: home.to_path_buf() };
    if let Some(record) = read_tag_record(&p, tag).filter(|r| r.verdict == "green" && r.tree == tree && r.commit == commit) {
        let source = match record.gate_elapsed_s {
            Some(s) => format!("the tag's own record ({} for this tree, {s:.0} s, run {})", record.source, record.at),
            None => format!("the tag's own record ({} for this tree, run {})", record.source, record.at),
        };
        return Ok(VerifyRecord { tree, item: record.item, repo: record.repo, source, at: record.at });
    }
    bail!(
        "release-unverified: main's HEAD {commit} (tree {tree}) has no green {GATE_ITEM} record: {} holds no green row for this tree (the last landed task's gate ran on its own tree) and {} has no record for this tree. Land the tree through a gate, or run `sandbar release cut --version <version> --gate` to run ./verify.sh once and keep the tag's own record",
        home.join("sandbar.db").display(),
        tag_record_path(&p, tag).display()
    )
}

/// `--gate`: run the project's gate once for a tree landed without checks (a `land-only`
/// landing records no verification row). The cut cache is handed to the gate, so `./verify.sh`
/// sees a release profile already built and tests in release mode against the same artifacts.
pub fn run_gate(root: &Path, cache: &BuildCache) -> anyhow::Result<Duration> {
    let t0 = Instant::now();
    eprintln!("[release] gate: ./verify.sh in {} (target {})", root.display(), cache.target("sandbar").display());
    let status = Command::new("./verify.sh")
        .current_dir(root)
        .env("CARGO_TARGET_DIR", cache.target("sandbar"))
        .env("SANDBAR_UI_TARGET_DIR", cache.ui_target())
        .status()
        .context("release-verify-failed: cannot run ./verify.sh")?;
    if !status.success() {
        bail!("release-verify-failed: ./verify.sh exited {} (tree {})", status.code().unwrap_or(-1), root.display());
    }
    Ok(t0.elapsed())
}

/// One binary starts. `--version` is the check; the front-end and the gateway have no such
/// flag, so for them the process reaching its own argument handling (its usage, exit 2) is
/// the same proof that it loaded and ran. Returns the line a person reads.
pub fn binary_starts(path: &Path, name: &str) -> anyhow::Result<String> {
    if !path.is_file() {
        bail!("release-smoke-failed: {name} is missing at {}", path.display());
    }
    let out = Command::new(path).arg("--version").output().with_context(|| format!("release-smoke-failed: cannot run {} {name}", path.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let said = format!("{stdout}{stderr}");
    let version = out.status.success() && !stdout.trim().is_empty();
    let usage = out.status.code() == Some(2) && (said.contains(&format!("usage: {name}")) || said.contains(&format!("Usage: {name}")));
    if version {
        return Ok(stdout.trim().split('\n').next().unwrap_or_default().to_owned());
    }
    if usage {
        return Ok(format!("{name}: started (it has no --version flag; it printed its usage and exited 2)"));
    }
    let first = said.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    bail!("release-smoke-failed: {name} --version exited {}: {first}", out.status.code().unwrap_or(-1))
}

/// The front-end's real-event tests, once, on the release-mode build of them if the cut cache
/// holds one. The release binary itself carries no GPUI test platform (the `ui-tests`
/// feature), so when the cache has no such build the smoke says so and moves on: `./verify.sh`
/// is where they run on this host.
pub fn event_tests(cache: &BuildCache, ui_dir: &Path) -> anyhow::Result<String> {
    let deps = cache.ui_target().join("release/deps");
    let Some(binary) = newest_artifact(&deps, "real_events") else {
        return Ok(format!(
            "ui-events: skipped: the release build carries no GPUI test platform (the ui-tests feature) and {} holds no release-mode event-test binary; ./verify.sh runs them on this host",
            deps.display()
        ));
    };
    let out = Command::new(&binary).current_dir(ui_dir).output().with_context(|| format!("release-smoke-failed: cannot run {}", binary.display()))?;
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let summary = said.lines().rev().find(|l| l.trim_start().starts_with("test result:")).unwrap_or("").trim().to_owned();
    if !out.status.success() {
        let why = said.lines().rev().find(|l| l.contains("FAILED") || l.contains("panicked")).unwrap_or(summary.as_str());
        bail!("release-smoke-failed: the front-end's event tests failed: {why}");
    }
    Ok(format!("ui-events: {summary} ({})", binary.display()))
}

/// The newest executable in `dir` whose name starts with `stem` (cargo's test binaries are
/// `real_events-<hash>`).
fn newest_artifact(dir: &Path, stem: &str) -> Option<PathBuf> {
    let mut found: Option<(std::time::SystemTime, PathBuf)> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with(stem) || name.ends_with(".d") {
            continue;
        }
        let path = e.path();
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
            continue;
        }
        let at = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if found.as_ref().is_none_or(|(b, _)| at > *b) {
            found = Some((at, path));
        }
    }
    found.map(|(_, p)| p)
}

/// After `release use`: the selected release answers on its API (`GET /v1/status`) and the
/// model catalogue loads (`GET /v1/models`). When a control plane is already running in this
/// data directory the check asks it (the cut must not restart a host that is serving tasks);
/// when none runs, the cut starts the selected release once and stops it again.
fn api_and_catalogue(p: &Paths, version: &str) -> anyhow::Result<String> {
    select_release(p, version)?;
    let port = p.api_port();
    if status_or_none(port).is_some() {
        let models = catalogue(port)?;
        return Ok(format!("api: http://127.0.0.1:{port}/v1 answered; the model catalogue loads ({models} model(s)); release {version} is selected"));
    }
    let release = load_release(p, version)?;
    let bin = release.verify_binary("sandbar")?;
    let up = Command::new(&bin).arg("up").env("SANDBAR_HOME", &p.home).output().context("release-smoke-failed: cannot run the release's `sandbar up`")?;
    let said = format!("{}{}", String::from_utf8_lossy(&up.stdout), String::from_utf8_lossy(&up.stderr));
    if !up.status.success() {
        // A host that was never set up has no gateway configuration; the release itself is
        // not at fault, so the check says what it could not do instead of failing the cut.
        if said.contains("no gateway configuration") {
            return Ok(format!("api: skipped: no gateway configuration in {} (run `sandbar setup`); nothing is running to answer", p.home.display()));
        }
        bail!("release-smoke-failed: the release's `sandbar up` exited {}: {}", up.status.code().unwrap_or(-1), said.lines().rev().take(3).collect::<Vec<_>>().join(" | "));
    }
    let t0 = Instant::now();
    let mut answered = false;
    while t0.elapsed() < Duration::from_secs(60) {
        if status_or_none(port).is_some() {
            answered = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let models = if answered { catalogue(port)? } else { bail!("release-smoke-failed: the release started but did not answer GET /v1/status within 60 s (see {})", p.log().join("serve.log").display()) };
    let down = Command::new(&bin).arg("down").env("SANDBAR_HOME", &p.home).output().context("release-smoke-failed: cannot run the release's `sandbar down`")?;
    if !down.status.success() {
        bail!("release-smoke-failed: the release answered, but `sandbar down` exited {}: {}", down.status.code().unwrap_or(-1), String::from_utf8_lossy(&down.stderr).lines().rev().take(3).collect::<Vec<_>>().join(" | "));
    }
    Ok(format!("api: http://127.0.0.1:{port}/v1 answered after the release's own `sandbar up`; the model catalogue loads ({models} model(s)); started once for the smoke and stopped again"))
}

const USER_DOCS: &str = "docs/user";

fn declared_user_docs(root: &Path) -> anyhow::Result<Option<PathBuf>> {
    let Some(workspace) = root.parent() else { return Ok(None) };
    let Some(dir) = sandbar_agent::guide::declared_user_dir(workspace) else { return Ok(None) };
    if !dir.is_dir() {
        bail!("release-user-docs-missing: the declared user documents {} do not exist", dir.display());
    }
    Ok(Some(dir))
}

fn guide_topics(docs: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(docs.join("guide")) else { return out };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        if let Some(id) = path.file_stem().and_then(|x| x.to_str()) {
            out.push(id.to_owned());
        }
    }
    out.sort();
    out
}

fn index_topics(index: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in index.lines().skip(1) {
        let line = line.trim_end();
        if line.trim().is_empty() || line.starts_with("no guide documents under") {
            continue;
        }
        if line.starts_with("Read one topic with") {
            break;
        }
        let id = line.split("  ").next().unwrap_or(line).trim();
        if !id.is_empty() {
            out.push(id.to_owned());
        }
    }
    out
}

fn topic_path(id: &str) -> String {
    let mut out = String::from("/v1/guide/");
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn free_port() -> anyhow::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).context("release-guide-check-failed: cannot bind a free port on 127.0.0.1")?;
    Ok(listener.local_addr().context("release-guide-check-failed: cannot read the address of a free port")?.port())
}

fn log_tail(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" | ")
}

struct InstalledReleaseProbe {
    children: Vec<Child>,
    dir: PathBuf,
}

impl Drop for InstalledReleaseProbe {
    fn drop(&mut self) {
        for child in self.children.iter_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start_installed_release(p: &Paths, version: &str) -> anyhow::Result<(InstalledReleaseProbe, u16)> {
    let release = load_release(p, version)?;
    let sandbar = release.verify_binary("sandbar")?;
    let temporal = release.verify_binary("temporal")?;
    let bin_dir = release.dir.join("bin");
    let dir = p.releases().join(format!(".guide-probe-{version}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).with_context(|| format!("cannot clear {}", dir.display()))?;
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let mut probe = InstalledReleaseProbe { children: Vec::new(), dir: dir.clone() };
    let temporal_port = free_port()?;
    let ui_port = free_port()?;
    let api_port = free_port()?;
    let gateway_admin_port = free_port()?;
    let gateway_proxy_port = free_port()?;
    crate::cli::paths::write_ports(
        &dir,
        &crate::cli::paths::Ports { api_port, gateway_proxy_port, gateway_admin_port, temporal_port, temporal_ui_port: ui_port },
    )
    .with_context(|| format!("cannot write the ports of {}", dir.display()))?;
    let temporal_log = std::fs::File::create(dir.join("temporal.log")).with_context(|| format!("cannot create {}", dir.join("temporal.log").display()))?;
    let mut temporal_cmd = Command::new(&temporal);
    temporal_cmd
        .args(["server", "start-dev", "--ip", "127.0.0.1", "--port", &temporal_port.to_string(), "--ui-port", &ui_port.to_string(), "--db-filename"])
        .arg(dir.join("temporal.db"))
        .args(["--log-level", "warn"])
        .env("SANDBAR_HOME", &dir)
        .env("PATH", &bin_dir)
        .stdout(Stdio::null())
        .stderr(temporal_log);
    crate::cli::lifecycle::clean_env(&mut temporal_cmd);
    probe.children.push(temporal_cmd.spawn().with_context(|| format!("release-guide-check-failed: cannot run {}", temporal.display()))?);
    if !crate::cli::procs::wait_port(temporal_port, true, Duration::from_secs(40)) {
        bail!("release-guide-check-failed: the installed release's Temporal did not open 127.0.0.1:{temporal_port} within 40 s: {}", log_tail(&dir.join("temporal.log")));
    }
    let serve_log = std::fs::File::create(dir.join("serve.log")).with_context(|| format!("cannot create {}", dir.join("serve.log").display()))?;
    let mut serve_cmd = Command::new(&sandbar);
    serve_cmd
        .arg("serve")
        .env("SANDBAR_HOME", &dir)
        .env("TEMPORAL_ADDRESS", format!("http://127.0.0.1:{temporal_port}"))
        .env("SANDBAR_API_PORT", api_port.to_string())
        .env("SANDBAR_GATEWAY_ADMIN", format!("http://127.0.0.1:{gateway_admin_port}"))
        .env("SANDBAR_GATEWAY_PROXY", format!("http://127.0.0.1:{gateway_proxy_port}"))
        .env("PATH", &bin_dir)
        .stdout(Stdio::null())
        .stderr(serve_log);
    crate::cli::lifecycle::clean_env(&mut serve_cmd);
    probe.children.push(serve_cmd.spawn().with_context(|| format!("release-guide-check-failed: cannot run {}", sandbar.display()))?);
    let t0 = Instant::now();
    let mut answered = false;
    while t0.elapsed() < Duration::from_secs(60) {
        if status_or_none(api_port).is_some() {
            answered = true;
            break;
        }
        if probe.children.last_mut().is_some_and(|child| matches!(child.try_wait(), Ok(Some(_)))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if !answered {
        bail!("release-guide-check-failed: the installed release {} did not answer GET /v1/status within 60 s: {}", release.dir.display(), log_tail(&dir.join("serve.log")));
    }
    Ok((probe, api_port))
}

fn installed_guide(port: u16, installed: &Path, declared: Option<&Path>) -> anyhow::Result<String> {
    let docs = installed.join(USER_DOCS);
    let installed_topics = guide_topics(&docs);
    if let Some(source) = declared {
        let declared_topics = guide_topics(source);
        let kept = declared_topics.iter().filter(|t| installed_topics.contains(t)).count();
        if !docs.is_dir() || kept != declared_topics.len() {
            bail!(
                "release-user-docs-lost: the installed release directory {} carries {kept} of the {} user document topic(s) the project declares at {}; the packaging dropped {}, so this release cannot serve its own user documents and is not selectable",
                installed.display(),
                declared_topics.len(),
                source.display(),
                docs.display()
            );
        }
    }
    let (status, index) = http_get_raw(port, "/v1/guide", Duration::from_secs(5))?;
    if status != 200 {
        bail!("release-guide-unserveable: the installed release answered {status} to GET /v1/guide: {}", index.lines().next().unwrap_or(""));
    }
    let listed = index_topics(&index);
    let unlisted: Vec<&String> = installed_topics.iter().filter(|t| !listed.contains(t)).collect();
    if !unlisted.is_empty() {
        let names = unlisted.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(", ");
        bail!("release-guide-unserveable: the guide index the installed release serves does not list {names} from {}", docs.join("guide").display());
    }
    for id in &listed {
        let (status, body) = http_get_raw(port, &topic_path(id), Duration::from_secs(5))?;
        if status != 200 {
            bail!("release-guide-unserveable: the installed release answered {status} to GET /v1/guide/{id}, a topic its own index lists");
        }
        let file = docs.join("guide").join(format!("{id}.md"));
        let text = std::fs::read_to_string(&file).with_context(|| format!("release-guide-unserveable: the index the installed release serves lists {id}, which its installed directory {} does not carry", file.display()))?;
        if body != text {
            bail!("release-guide-unserveable: GET /v1/guide/{id} does not serve the installed release's own {}", file.display());
        }
    }
    Ok(match declared {
        Some(_) => format!("guide: the installed release {} serves its index and every topic it lists ({} topic(s) from {})", installed.display(), listed.len(), docs.display()),
        None => format!("guide: the project declares no user documents; the installed release {} serves an index listing {} topic(s)", installed.display(), listed.len()),
    })
}

fn installed_guide_check(p: &Paths, version: &str, declared: Option<&Path>) -> anyhow::Result<String> {
    let (probe, port) = start_installed_release(p, version)?;
    let line = installed_guide(port, &release_dir(p, version), declared);
    drop(probe);
    line
}

fn copy_tree(src: &Path, dst: &Path, what: &str) -> anyhow::Result<()> {
    std::fs::create_dir_all(dst).with_context(|| format!("release-build-failed: cannot create {}", dst.display()))?;
    for entry in std::fs::read_dir(src).with_context(|| format!("release-build-failed: cannot read {}", src.display()))? {
        let entry = entry?;
        let path = entry.path();
        let to = dst.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&path, &to, what)?;
        } else if kind.is_file() {
            std::fs::copy(&path, &to).with_context(|| format!("release-build-failed: cannot copy {what} from {} to {}", path.display(), to.display()))?;
        }
    }
    Ok(())
}

/// `GET /v1/status`, or `None` when nothing answers.
fn status_or_none(port: u16) -> Option<Value> {
    http_get_json(port, "/v1/status", Duration::from_secs(2)).ok()
}

/// The model catalogue's size (`GET /v1/models`), refusing a body that is not a catalogue.
fn catalogue(port: u16) -> anyhow::Result<usize> {
    let v = http_get_json(port, "/v1/models", Duration::from_secs(10)).with_context(|| format!("release-smoke-failed: the model catalogue did not load from http://127.0.0.1:{port}/v1/models"))?;
    v.get("models").and_then(Value::as_array).map(Vec::len).ok_or_else(|| anyhow::anyhow!("release-smoke-failed: http://127.0.0.1:{port}/v1/models answered without a `models` list: {v}"))
}

/// One loopback GET with no proxy and a hard timeout: the smoke asks the API directly, so a
/// stray HTTP_PROXY on the host cannot answer for it.
fn http_get_raw(port: u16, path: &str, timeout: Duration) -> anyhow::Result<(u16, String)> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout).with_context(|| format!("nothing answers on 127.0.0.1:{port}"))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/markdown\r\nConnection: close\r\n\r\n").context("cannot write the request")?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).context("cannot read the answer")?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_ref(), ""));
    let status: u16 = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Ok((status, body.to_owned()))
}

fn http_get_json(port: u16, path: &str, timeout: Duration) -> anyhow::Result<Value> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout).with_context(|| format!("nothing answers on 127.0.0.1:{port}"))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n").context("cannot write the request")?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).context("cannot read the answer")?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_ref(), ""));
    let status: u16 = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    if status != 200 {
        bail!("GET {path} answered {status}: {}", body.lines().next().unwrap_or(""));
    }
    serde_json::from_str(body.trim()).with_context(|| format!("GET {path} did not answer JSON"))
}

fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).env("GIT_TERMINAL_PROMPT", "0").output().with_context(|| format!("release-git-failed: cannot run git {} in {}", args.join(" "), dir.display()))?;
    if !out.status.success() {
        bail!("release-git-failed: git {} in {} exited {}: {}", args.join(" "), dir.display(), out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Every regular file under `dir`, with `/`-separated relative paths, except the manifest.
pub fn hash_tree(dir: &Path) -> anyhow::Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    hash_dir(dir, dir, &mut out)?;
    Ok(out)
}

fn hash_dir(root: &Path, dir: &Path, out: &mut BTreeMap<String, String>) -> anyhow::Result<()> {
    for e in std::fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let e = e?;
        let path = e.path();
        let ft = e.file_type()?;
        if ft.is_dir() {
            hash_dir(root, &path, out)?;
        } else if ft.is_file() || ft.is_symlink() {
            let rel = path.strip_prefix(root).context("a file outside the release directory")?.to_string_lossy().replace('\\', "/");
            if rel == MANIFEST {
                continue;
            }
            out.insert(rel, sha256_file(&path)?);
        }
    }
    Ok(())
}

pub fn sha256_file(path: &Path) -> anyhow::Result<String> {
    let mut f = std::fs::File::open(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).with_context(|| format!("cannot read {}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finish())
}

/// A small, dependency-free SHA-256 implementation (the release manifest needs one and the
/// control crate otherwise has no hashing dependency).
struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buflen: usize,
    len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19],
            buf: [0; 64],
            buflen: 0,
            len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.len = self.len.wrapping_add(data.len() as u64);
        if self.buflen > 0 {
            let take = (64 - self.buflen).min(data.len());
            self.buf[self.buflen..self.buflen + take].copy_from_slice(&data[..take]);
            self.buflen += take;
            data = &data[take..];
            if self.buflen == 64 {
                let block = self.buf;
                self.block(&block);
                self.buflen = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.block(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buflen = data.len();
        }
    }

    fn finish(mut self) -> String {
        let bit_len = self.len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buflen != 56 {
            self.update(&[0]);
        }
        self.update(&bit_len.to_be_bytes());
        self.state.iter().map(|w| format!("{w:08x}")).collect()
    }

    fn block(&mut self, block: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

#[cfg(test)]
mod sign_tests;
#[cfg(test)]
mod tests;
