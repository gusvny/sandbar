#![cfg(target_os = "macos")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sandbar_ctl::cli::release::{APP_BUNDLE_EXECUTABLE, APP_HOME_FILE, APP_LAUNCHER_MODE, is_mach_o};

struct Bundle {
    home: PathBuf,
    root: PathBuf,
    exe: PathBuf,
}

fn a_bundle(tag: &str) -> Bundle {
    let root = sandbar_ctl::test_dir(tag);
    let home = root.join("home");
    let app = home.join("Sandbar.app");
    let contents = app.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS")).unwrap();
    std::fs::create_dir_all(contents.join("Resources")).unwrap();
    std::fs::create_dir_all(home.join("releases")).unwrap();
    let exe = contents.join("MacOS").join(APP_BUNDLE_EXECUTABLE);
    std::fs::copy(env!("CARGO_BIN_EXE_sandbar-app"), &exe).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(APP_LAUNCHER_MODE)).unwrap();
    std::fs::write(contents.join("Resources").join(APP_HOME_FILE), home.to_string_lossy().as_bytes()).unwrap();
    std::fs::write(contents.join("Info.plist"), "Info.plist").unwrap();
    assert!(is_mach_o(&std::fs::read(&exe).unwrap()), "the launcher this release carries is a Mach-O, so `sandbar release shortcut` accepts it as the bundle's executable");
    Bundle { home, root, exe }
}

fn a_release(b: &Bundle, sandbar: &str, ui: &str) -> PathBuf {
    let bin = b.home.join("releases/1.2.3/bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, text) in [("sandbar", sandbar), ("sandbar-ui", ui)] {
        let path = bin.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

fn select(b: &Bundle) {
    std::fs::write(b.home.join("releases/current"), "1.2.3\n").unwrap();
}

fn output(mut cmd: Command) -> Output {
    for attempt in 0..50 {
        match cmd.output() {
            Ok(out) => return out,
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 49 => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) => panic!("cannot run the launcher: {e}"),
        }
    }
    unreachable!()
}

fn run(b: &Bundle) -> Command {
    let mut cmd = Command::new(&b.exe);
    cmd.env_remove("SANDBAR_NO_UP").env_remove("SANDBAR_APP_CLI").env_remove("SANDBAR_HOME");
    cmd
}

#[test]
fn the_real_launcher_is_a_mach_o_and_passes_the_bundle_check() {
    let b = a_bundle("launcher-mach-o");
    let _ = std::fs::remove_dir_all(&b.root);
}

#[test]
fn the_launcher_execs_the_window_telling_it_the_cli_and_runs_no_stack_itself() {
    let b = a_bundle("launcher-window-owns-the-stack");
    let order = b.root.join("order");
    let cli = format!("#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nexit 0\n", order.display());
    let ui = format!("#!/bin/sh\nprintf 'ui %s %s\\n' \"$SANDBAR_APP_CLI\" \"$PPID\" >> '{}'\nexit 0\n", order.display());
    let bin = a_release(&b, &cli, &ui);
    select(&b);
    assert!(output(run(&b)).status.success());
    assert_eq!(std::fs::read_to_string(&order).unwrap(), format!("ui {} {}\n", bin.join("sandbar").display(), std::process::id()), "the window is told the CLI, replaces the launcher (its parent is the launcher's own), and nothing else ran");

    std::fs::remove_file(&order).unwrap();
    let failing = format!("#!/bin/sh\nprintf 'ui %s\\n' \"$SANDBAR_APP_CLI\" >> '{}'\nexit 7\n", order.display());
    std::fs::write(bin.join("sandbar-ui"), failing).unwrap();
    assert_eq!(output(run(&b)).status.code(), Some(7), "the launcher exits as the window did");
    assert_eq!(std::fs::read_to_string(&order).unwrap(), format!("ui {}\n", bin.join("sandbar").display()), "a window that died without asking is the window's own to stop (the stack it started stays up for the next launch)");

    std::fs::remove_file(&order).unwrap();
    std::fs::write(bin.join("sandbar-ui"), ui).unwrap();
    let mut cmd = run(&b);
    cmd.env("SANDBAR_NO_UP", "1");
    assert!(output(cmd).status.success());
    assert_eq!(std::fs::read_to_string(&order).unwrap(), format!("ui  {}\n", std::process::id()), "SANDBAR_NO_UP opens the window alone: it owns no CLI to start or stop");
    let _ = std::fs::remove_dir_all(&b.root);
}

#[test]
fn the_launcher_hands_the_stack_a_path_that_reaches_a_docker_installed_outside_the_system_directories() {
    let b = a_bundle("launcher-path");
    let seen = b.root.join("path");
    let ui = format!("#!/bin/sh\nprintf '%s\\n' \"$PATH\" >> '{}'\nexit 0\n", seen.display());
    a_release(&b, "#!/bin/sh\nexit 0\n", &ui);
    select(&b);

    let mut cmd = run(&b);
    cmd.env("PATH", "/usr/bin:/bin").env("HOME", "/Users/someone");
    assert!(output(cmd).status.success());
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), "/usr/bin:/bin:/Users/someone/.cargo/bin:/usr/local/bin:/opt/homebrew/bin\n", "the system's own tools keep their place; the toolchain and a runtime installed elsewhere are reached after them");

    std::fs::remove_file(&seen).unwrap();
    let mut cmd = run(&b);
    cmd.env("PATH", "").env("HOME", "/Users/someone");
    assert!(output(cmd).status.success());
    let said = std::fs::read_to_string(&seen).unwrap();
    assert_eq!(said, "/Users/someone/.cargo/bin:/usr/local/bin:/opt/homebrew/bin\n", "with an empty PATH the three directories are the whole of it, and no empty element stands for the current directory: {said:?}");

    std::fs::remove_file(&seen).unwrap();
    let mut cmd = run(&b);
    cmd.env("PATH", "").env_remove("HOME");
    assert!(output(cmd).status.success());
    let said = std::fs::read_to_string(&seen).unwrap();
    assert_eq!(said, "/usr/local/bin:/opt/homebrew/bin\n", "with no HOME there is no cargo directory to reach, and nothing stands in for one: {said:?}");
    let _ = std::fs::remove_dir_all(&b.root);
}

#[test]
fn the_launcher_hands_the_stack_a_path_that_reaches_the_cargo_in_the_home_directory() {
    let b = a_bundle("launcher-cargo");
    let person = b.root.join("person");
    let elsewhere = b.root.join("elsewhere");
    std::fs::create_dir_all(person.join(".cargo/bin")).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    for dir in [person.join(".cargo/bin"), elsewhere.clone()] {
        let cargo = dir.join("cargo");
        std::fs::write(&cargo, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let seen = b.root.join("cargo");
    let ui = format!("#!/bin/sh\ncommand -v cargo >> '{}'\nexit 0\n", seen.display());
    a_release(&b, "#!/bin/sh\nexit 0\n", &ui);
    select(&b);

    let mut cmd = run(&b);
    cmd.env("PATH", "/usr/bin:/bin").env("HOME", &person).env_remove("CARGO_HOME");
    assert!(output(cmd).status.success());
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), format!("{}\n", person.join(".cargo/bin/cargo").display()), "the stack the window starts finds cargo under the home directory, where LaunchServices' PATH does not reach");

    std::fs::remove_file(&seen).unwrap();
    let mut cmd = run(&b);
    cmd.env("PATH", format!("/usr/bin:/bin:{}", elsewhere.display())).env("HOME", &person);
    assert!(output(cmd).status.success());
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), format!("{}\n", elsewhere.join("cargo").display()), "a cargo the launcher was started with keeps its place; the home directory's is reached only after it");
    let _ = std::fs::remove_dir_all(&b.root);
}

#[test]
fn the_launcher_raises_how_many_files_its_components_may_open_before_it_execs_the_window() {
    let b = a_bundle("launcher-open-files");
    let seen_ui = b.root.join("ui-files");
    let ui = format!("#!/bin/sh\nulimit -n > '{}'\nexit 0\n", seen_ui.display());
    a_release(&b, "#!/bin/sh\nexit 0\n", &ui);
    select(&b);

    let hard = Command::new("sh").args(["-c", "ulimit -Hn"]).output().unwrap();
    let hard = String::from_utf8_lossy(&hard.stdout).trim().to_owned();
    let Some(expected) = [65536usize, 4096, 1024].into_iter().find(|n| hard == "unlimited" || hard.parse::<usize>().is_ok_and(|h| *n <= h)) else {
        eprintln!("note: this host's hard open-file limit is {hard}; the launcher cannot raise it here, so the raise was not measured");
        let _ = std::fs::remove_dir_all(&b.root);
        return;
    };

    let mut cmd = Command::new("sh");
    cmd.args(["-c", &format!("ulimit -S -n 128; exec '{}'", b.exe.display())]);
    cmd.env_remove("SANDBAR_NO_UP").env_remove("SANDBAR_APP_CLI");
    let out = output(cmd);
    assert!(out.status.success(), "the launcher ends as the window did: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(&seen_ui).unwrap(), format!("{expected}\n"), "the window, and the stack it starts, may open {expected} files at once; the launcher itself started with 128");
    let _ = std::fs::remove_dir_all(&b.root);
}

#[test]
fn a_missing_current_explains_and_exits_one() {
    let b = a_bundle("launcher-no-current");
    a_release(&b, "#!/bin/sh\nexit 0\n", "#!/bin/sh\nexit 0\n");
    let mut cmd = run(&b);
    cmd.env("PATH", "");
    let out = output(cmd);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("No sandbar release is selected"));
    let _ = std::fs::remove_dir_all(&b.root);
}

#[test]
fn an_incomplete_release_explains_and_exits_one() {
    let b = a_bundle("launcher-incomplete");
    let bin = a_release(&b, "#!/bin/sh\nexit 0\n", "#!/bin/sh\nexit 0\n");
    select(&b);
    std::fs::remove_file(bin.join("sandbar-ui")).unwrap();
    let mut cmd = run(&b);
    cmd.env("PATH", "");
    let out = output(cmd);
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("The selected sandbar release is incomplete"), "{said}");
    let _ = std::fs::remove_dir_all(&b.root);
}

#[test]
fn a_bundle_without_its_home_file_explains_and_exits_one() {
    let b = a_bundle("launcher-no-home-file");
    std::fs::remove_file(b.root.join("home/Sandbar.app/Contents/Resources").join(APP_HOME_FILE)).unwrap();
    let mut cmd = run(&b);
    cmd.env("PATH", "");
    let out = output(cmd);
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("Sandbar.app is incomplete") && said.contains("sandbar release shortcut"), "{said}");
    let _ = std::fs::remove_dir_all(&b.root);
}

#[test]
fn the_launcher_sets_the_data_directory_the_bundle_names_even_when_the_environment_says_otherwise() {
    let b = a_bundle("launcher-home");
    let seen = b.root.join("home-seen");
    let ui = format!("#!/bin/sh\nprintf '%s\\n' \"$SANDBAR_HOME\" > '{}'\nexit 0\n", seen.display());
    a_release(&b, "#!/bin/sh\nexit 0\n", &ui);
    select(&b);
    let mut cmd = run(&b);
    cmd.env("SANDBAR_HOME", "/elsewhere/entirely");
    assert!(output(cmd).status.success());
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), format!("{}\n", b.home.display()), "the bundle's own data directory wins over what LaunchServices or a terminal passed");
    let _ = std::fs::remove_dir_all(&b.root);
}

#[test]
fn a_launcher_outside_a_bundle_explains_and_exits_one() {
    let exe = Path::new(env!("CARGO_BIN_EXE_sandbar-app"));
    let out = Command::new(exe).env("PATH", "").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("Sandbar.app is incomplete") && said.contains("sandbar release shortcut"), "{said}");
}
