#![allow(unreachable_pub)]
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub const HOMEBREW_BINS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

pub fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

pub fn on_path(path: Option<&OsStr>, name: &str) -> Option<PathBuf> {
    path.map(|p| std::env::split_paths(p).filter(|d| !d.as_os_str().is_empty()).map(|d| d.join(name)).find(|c| is_program(c))).unwrap_or_default()
}

pub fn dirs(cargo_home: Option<&OsStr>, home: Option<&OsStr>) -> Vec<PathBuf> {
    let cargo_home = cargo_home.filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| home.filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".cargo")));
    let mut dirs: Vec<PathBuf> = cargo_home.map(|c| c.join("bin")).into_iter().collect();
    dirs.extend(HOMEBREW_BINS.iter().map(PathBuf::from));
    dirs
}

pub fn cargo_not_on_path(path: Option<&OsStr>, cargo_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    if on_path(path, "cargo").is_some() {
        return None;
    }
    dirs(cargo_home, home).iter().map(|d| d.join("cargo")).find(|c| is_program(c))
}

fn path_with(path: Option<&OsStr>, dir: &Path) -> OsString {
    let mut dirs: Vec<PathBuf> = path.filter(|p| !p.is_empty()).map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    dirs.push(dir.to_path_buf());
    std::env::join_paths(dirs).expect("a PATH joins: no directory of it holds a NUL byte")
}

pub fn path_for_verification(path: Option<&OsStr>, cargo_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<OsString> {
    cargo_not_on_path(path, cargo_home, home).and_then(|cargo| cargo.parent().map(|dir| path_with(path, dir)))
}

pub fn own_path_for_verification() -> Option<OsString> {
    path_for_verification(std::env::var_os("PATH").as_deref(), std::env::var_os("CARGO_HOME").as_deref(), std::env::var_os("HOME").as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn write_program(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let temp = path.with_extension("writing");
        std::fs::write(&temp, body).unwrap();
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&temp, path).unwrap();
    }

    #[test]
    fn a_path_that_reaches_no_cargo_is_handed_down_with_the_first_toolchain_directory_that_holds_one() {
        let d = crate::test_dir("toolchain-path");
        let home = d.join("person");
        write_program(&home.join(".cargo/bin/cargo"), "#!/bin/sh\necho cargo 1.97.1\n");
        let elsewhere = d.join("elsewhere");
        write_program(&elsewhere.join("bin/cargo"), "#!/bin/sh\necho cargo 1.97.1\n");
        let bare = OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin");

        assert_eq!(path_for_verification(Some(bare), None, Some(home.as_os_str())), Some(OsString::from(format!("{}:{}", bare.to_string_lossy(), home.join(".cargo/bin").display()))), "the home directory's .cargo/bin goes after the PATH, as the gate takes it");
        assert_eq!(path_for_verification(Some(bare), Some(elsewhere.as_os_str()), Some(home.as_os_str())), Some(OsString::from(format!("{}:{}", bare.to_string_lossy(), elsewhere.join("bin").display()))), "the cargo home is looked in before the home directory");
        assert_eq!(path_for_verification(None, None, Some(home.as_os_str())), Some(home.join(".cargo/bin").into_os_string()), "with no PATH at all the directory stands alone");
        assert_eq!(path_for_verification(Some(OsStr::new("")), None, Some(home.as_os_str())), Some(home.join(".cargo/bin").into_os_string()), "an empty PATH gets the directory alone: no empty element stands for the working directory");

        let reaches = format!("{}:/usr/bin:/bin", home.join(".cargo/bin").display());
        assert_eq!(path_for_verification(Some(OsStr::new(&reaches)), None, Some(home.as_os_str())), None, "a PATH that already reaches a cargo is handed down as it is");
        let empty_first = OsStr::new(":/usr/bin:/bin");
        assert_eq!(path_for_verification(Some(empty_first), None, Some(home.as_os_str())), Some(OsString::from(format!("{}:{}", empty_first.to_string_lossy(), home.join(".cargo/bin").display()))), "an empty element of the PATH is the caller's and is kept");

        if !is_program(Path::new("/opt/homebrew/bin/cargo")) && !is_program(Path::new("/usr/local/bin/cargo")) {
            assert_eq!(path_for_verification(Some(bare), Some(d.join("nowhere").as_os_str()), None), None, "with no cargo anywhere the PATH is handed down as it is, and the command fails as it would have");
        }
        assert_eq!(dirs(None, None), vec![PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")], "an empty home adds no directory, and neither does none");
        assert_eq!(dirs(Some(OsStr::new("")), Some(home.as_os_str())), vec![home.join(".cargo/bin"), PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")], "an empty cargo home falls back to the home directory's .cargo");
        let _ = std::fs::remove_dir_all(&d);
    }
}
