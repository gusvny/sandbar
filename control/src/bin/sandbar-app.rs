use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const HOME_FILE: &str = "sandbar-home";
const OPEN_FILES_TARGETS: [libc::rlim_t; 3] = [65536, 4096, 1024];

fn main() -> ExitCode {
    match launch() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => fail(&message),
    }
}

fn launch() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find my own executable: {e}"))?;
    let home = home_from_bundle(&exe)?;
    let version = std::fs::read_to_string(home.join("releases").join("current"))
        .ok()
        .and_then(|text| text.lines().next().map(|line| line.trim().to_owned()))
        .unwrap_or_default();
    if version.is_empty() {
        return Err("No sandbar release is selected. Run: sandbar release use <version>".to_owned());
    }
    let release = home.join("releases").join(&version);
    let cli = release.join("bin").join("sandbar");
    let ui = release.join("bin").join("sandbar-ui");
    if !is_executable(&cli) || !is_executable(&ui) {
        return Err("The selected sandbar release is incomplete. Run: sandbar release use <version>".to_owned());
    }
    raise_open_files();
    let window_owns_the_stack = std::env::var_os("SANDBAR_NO_UP").is_none_or(|value| value.is_empty());
    let mut window = child(&ui, &home);
    if window_owns_the_stack {
        window.env("SANDBAR_APP_CLI", &cli);
    }
    let error = window.exec();
    Err(format!("cannot run {}: {error}", ui.display()))
}

fn home_from_bundle(exe: &Path) -> Result<PathBuf, String> {
    let Some(contents) = exe.parent().and_then(Path::parent) else {
        return Err(format!("{} is not inside Sandbar.app; run: sandbar release shortcut", exe.display()));
    };
    let file = contents.join("Resources").join(HOME_FILE);
    let text = std::fs::read_to_string(&file).map_err(|_| format!("Sandbar.app is incomplete: no {}. Run: sandbar release shortcut", file.display()))?;
    Ok(PathBuf::from(text.trim_end_matches(['\n', '\r'])))
}

fn child(program: impl AsRef<OsStr>, home: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env("SANDBAR_HOME", home).env("PATH", path_for_children());
    cmd
}

fn path_for_children() -> OsString {
    let mut path = OsString::new();
    if let Some(inherited) = std::env::var_os("PATH").filter(|value| !value.is_empty()) {
        path.push(inherited);
        path.push(":");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        path.push(home);
        path.push("/.cargo/bin:");
    }
    path.push("/usr/local/bin:/opt/homebrew/bin");
    path
}

fn raise_open_files() {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return;
    }
    if limit.rlim_cur == libc::RLIM_INFINITY || limit.rlim_cur >= OPEN_FILES_TARGETS[0] {
        return;
    }
    for target in OPEN_FILES_TARGETS {
        if limit.rlim_max != libc::RLIM_INFINITY && target > limit.rlim_max {
            continue;
        }
        let mut wanted = limit;
        wanted.rlim_cur = target;
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &wanted) } == 0 {
            return;
        }
    }
}

fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn fail(message: &str) -> ExitCode {
    let _ = Command::new("osascript")
        .args(["-e", "on run argv", "-e", "display alert \"sandbar\" message (item 1 of argv) as critical", "-e", "end run"])
        .arg(message)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    eprintln!("sandbar: {message}");
    ExitCode::from(1)
}
