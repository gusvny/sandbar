//! `sandbar migrate-dev`: separate a development instance that still lives in the plain
//! data directory from the release instance. It is a one-time move: the entries sandbar owns
//! go to the `-dev` directory with their permissions intact, then `ports.json` gives the
//! development instance its own ports. Every refusal happens before anything is created.
#![allow(unreachable_pub)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use anyhow::{Context as _, bail};

use crate::cli::args::Args;
use crate::cli::paths::{self, Paths, Ports};
use crate::cli::procs;

/// The entries `migrate-dev` owns. `releases/` is deliberately absent: the release instance
/// keeps it, and `ports.json` is not moved because the plain directory may not have one yet.
pub const MOVE: &[&str] = &["sandbar.db", "sandbar.db-shm", "sandbar.db-wal", "temporal.db", "gateway", "secrets", "run", "log"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub moved: Vec<String>,
    pub remaining: Vec<String>,
}

/// Move the owned entries from `plain` to `dev`. `running` is the answer to "is any sandbar
/// process running?"; the command asks `procs`, tests can pass it directly so no real process
/// is needed.
pub fn migrate_dev_at(build: &str, plain: &Path, dev: &Path, running: bool) -> anyhow::Result<Report> {
    if build != "dev" {
        bail!("migrate-dev-requires-dev-build: this is a {build} build; only a development build migrates its instance");
    }
    if !plain.is_dir() {
        bail!("migrate-dev-no-plain-data: {} does not exist (nothing to migrate)", plain.display());
    }
    if dev.exists() {
        bail!("migrate-dev-dev-exists: {} already exists; the development instance has already been migrated", dev.display());
    }
    if running {
        bail!("migrate-dev-running: sandbar is running; run `sandbar down` and stop any other sandbar process before migrating");
    }

    std::fs::create_dir_all(dev).with_context(|| format!("cannot create {}", dev.display()))?;
    std::fs::set_permissions(dev, std::fs::Permissions::from_mode(0o700)).with_context(|| format!("cannot set mode 700 on {}", dev.display()))?;

    let mut moved = Vec::new();
    for name in MOVE {
        let from = plain.join(name);
        if !from.exists() {
            continue;
        }
        let to = dev.join(name);
        std::fs::rename(&from, &to).with_context(|| format!("cannot move {} to {}", from.display(), to.display()))?;
        moved.push((*name).to_owned());
    }

    paths::write_ports(dev, &Ports::dev_instance())?;

    let mut remaining: Vec<String> = std::fs::read_dir(plain)
        .with_context(|| format!("cannot read {}", plain.display()))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    remaining.sort();
    Ok(Report { moved, remaining })
}

pub fn run(a: Args) -> anyhow::Result<()> {
    a.check(&[], &[])?;
    let (plain, dev) = Paths::migration_dirs();
    let running = procs::any_sandbar_running(&[&plain, &dev]);
    let report = migrate_dev_at(paths::BUILD, &plain, &dev, running)?;
    for name in &report.moved {
        println!("moved         {name}");
    }
    println!("dev directory {}", dev.display());
    let ports = Ports::dev_instance();
    println!(
        "ports          api_port {}  gateway_proxy_port {}  gateway_admin_port {}  temporal_port {}  temporal_ui_port {}",
        ports.api_port, ports.gateway_proxy_port, ports.gateway_admin_port, ports.temporal_port, ports.temporal_ui_port
    );
    if report.remaining.is_empty() {
        println!("remaining     (nothing)");
    } else {
        println!("remaining     {}", report.remaining.join(" "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = crate::test_dir(tag);
        let plain = root.join("sandbar");
        let dev = root.join("sandbar-dev");
        (root, plain, dev)
    }

    #[test]
    fn it_refuses_a_release_build() {
        let (root, plain, dev) = scratch("migrate-release");
        std::fs::create_dir_all(&plain).unwrap();
        let e = migrate_dev_at("release", &plain, &dev, false).unwrap_err().to_string();
        assert!(e.contains("migrate-dev-requires-dev-build"), "{e}");
        assert!(!dev.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn it_refuses_when_the_plain_directory_is_missing() {
        let (root, plain, dev) = scratch("migrate-no-plain");
        let e = migrate_dev_at("dev", &plain, &dev, false).unwrap_err().to_string();
        assert!(e.contains("migrate-dev-no-plain-data"), "{e}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn it_refuses_when_the_dev_directory_exists() {
        let (root, plain, dev) = scratch("migrate-dev-exists");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::create_dir_all(&dev).unwrap();
        let e = migrate_dev_at("dev", &plain, &dev, false).unwrap_err().to_string();
        assert!(e.contains("migrate-dev-dev-exists"), "{e}");
        assert!(plain.exists() && dev.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn it_refuses_while_sandbar_is_running() {
        let (root, plain, dev) = scratch("migrate-running");
        std::fs::create_dir_all(plain.join("run")).unwrap();
        std::fs::write(plain.join("sandbar.db"), b"db").unwrap();
        let e = migrate_dev_at("dev", &plain, &dev, true).unwrap_err().to_string();
        assert!(e.contains("migrate-dev-running"), "{e}");
        assert!(!dev.exists());
        assert!(plain.join("sandbar.db").exists(), "a refusal moves nothing");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn it_moves_only_sandbar_entries_with_their_permissions_and_writes_dev_ports() {
        let (root, plain, dev) = scratch("migrate-move");
        std::fs::create_dir_all(plain.join("secrets")).unwrap();
        std::fs::create_dir_all(plain.join("gateway")).unwrap();
        std::fs::create_dir_all(plain.join("run")).unwrap();
        std::fs::create_dir_all(plain.join("log")).unwrap();
        std::fs::write(plain.join("secrets/model-gateway.toml"), b"api_key = \"secret\"").unwrap();
        std::fs::set_permissions(plain.join("secrets"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(plain.join("secrets/model-gateway.toml"), std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(plain.join("sandbar.db"), b"db").unwrap();
        std::fs::set_permissions(plain.join("sandbar.db"), std::fs::Permissions::from_mode(0o640)).unwrap();
        std::fs::write(plain.join("temporal.db"), b"temporal").unwrap();
        std::fs::write(plain.join("foreign.txt"), b"not ours").unwrap();
        std::fs::create_dir_all(plain.join("releases/1.0.0")).unwrap();

        let report = migrate_dev_at("dev", &plain, &dev, false).unwrap();
        for name in MOVE {
            if name == &"sandbar.db-wal" || name == &"sandbar.db-shm" {
                continue;
            }
            assert!(report.moved.contains(&(*name).to_owned()), "moved {name}: {:?}", report.moved);
            assert!(dev.join(name).exists(), "{name} is in the -dev directory");
            assert!(!plain.join(name).exists(), "{name} is no longer in the plain directory");
        }
        assert_eq!(report.remaining, vec!["foreign.txt".to_owned(), "releases".to_owned()]);
        assert_eq!(std::fs::metadata(dev.join("secrets")).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(dev.join("secrets/model-gateway.toml")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(dev.join("sandbar.db")).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(std::fs::metadata(&dev).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(Ports::from_file(&dev).unwrap(), Ports::dev_instance());
        assert!(dev.join("ports.json").is_file());

        let e = migrate_dev_at("dev", &plain, &dev, false).unwrap_err().to_string();
        assert!(e.contains("migrate-dev-dev-exists"), "second run refuses: {e}");
        let _ = std::fs::remove_dir_all(root);
    }
}
