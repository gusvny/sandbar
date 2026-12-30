//! The host's disk, as sandbar measures it: the room left on the volume its data lives on,
//! the size of `.sandbar/runs`, and the build output under a task's worktrees.
//!
//! A task's worktree is where a project's build lands: `target/` at the worktree's root and
//! the members' own (`control/target`, `agent/target`, `ui/target`; a second repository's
//! `target/`). A front-end build is about 17 GB per worktree (GPUI's debug and release
//! targets and their dependencies), which is why build output is never part of what a kept
//! task keeps: the kept work is the git history and the branch.
#![allow(unreachable_pub)]
use std::path::{Path, PathBuf};

use crate::types::MEASURED_TREES_DIR;

/// Below this much free space the data disk is low: `sandbar status` says so in its status
/// line and the CLI warns before a task starts an agent round.
pub const LOW_FREE_BYTES: u64 = 10 * (1 << 30);

/// The name of a build output directory. Cargo's, and the same name in every member.
pub const TARGET: &str = "target";

/// The bytes free on the volume `path` lives on (statvfs's available blocks: what a process
/// may actually write), or `None` when no ancestor of `path` can be read. `path` itself need
/// not exist yet: the nearest existing ancestor answers for the volume it is on.
pub fn free_bytes(path: &Path) -> Option<u64> {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if p.exists() {
            return statvfs_free(p);
        }
        cur = p.parent();
    }
    None
}

fn statvfs_free(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt as _;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `buf` is a plain struct statvfs, zeroed and then filled by statvfs(3), which
    // writes nothing outside it; `c` is a NUL-terminated path.
    unsafe {
        let mut buf: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut buf) != 0 {
            return None;
        }
        Some(buf.f_bavail as u64 * buf.f_frsize as u64)
    }
}

/// The `target/` directories of the tree rooted at `root` (a worktree): its own `target/`
/// and the `target/` of every direct child that is a crate or workspace (a child with a
/// `Cargo.toml`: `control/`, `agent/`, `ui/`). A `target/` deeper than that is not this
/// tree's build output — a fetched crate's source directory is called `target` too
/// (`.../.cargo/registry/src/.../cc-1.11.3/src/target`) and is not ours to delete.
pub fn worktree_targets(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let root_target = root.join(TARGET);
    if root_target.is_dir() {
        out.push(root_target);
    }
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let member = e.path();
            if member.join("Cargo.toml").is_file() && member.join(TARGET).is_dir() {
                out.push(member.join(TARGET));
            }
        }
    }
    out
}

/// The build output under a task's directory: every worktree it holds. A task's worktrees
/// are the task directory's own children (`<runs>/<task>/<task>-<repo>`) and, in the older
/// layout, the children of its `run/` directory. The run directory's logs and the agent's
/// state (Pi's home, with its cargo registry) are not build output and are left alone.
pub fn task_targets(task_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(task_dir) else { return out };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let p = e.path();
        if e.file_name() == "run" || e.file_name() == MEASURED_TREES_DIR {
            if let Ok(inner) = std::fs::read_dir(&p) {
                for c in inner.flatten() {
                    if c.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        out.extend(worktree_targets(&c.path()));
                    }
                }
            }
            continue;
        }
        out.extend(worktree_targets(&p));
    }
    out
}

/// The bytes under `path`, recursively (a symlink's own size, not what it points at); 0 when
/// `path` does not exist.
pub fn dir_bytes(path: &Path) -> u64 {
    let Ok(md) = std::fs::symlink_metadata(path) else { return 0 };
    if !md.is_dir() {
        return md.len();
    }
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            n += dir_bytes(&e.path());
        }
    }
    n
}

/// What removing a tree's build output did: measured before anything was removed, so the
/// number is what went, not what is left.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removed {
    /// How many `target/` directories were removed.
    pub dirs: usize,
    /// The bytes they held.
    pub bytes: u64,
    /// A directory that could not be removed: `"<path>: <why>"`, one per failure.
    pub problems: Vec<String>,
}

impl Removed {
    pub fn nothing() -> Self {
        Self::default()
    }

    /// The one line a person reads: `"16.9 GiB in 3 target directories"`.
    pub fn line(&self) -> String {
        format!("{} in {} target director{}", human_bytes(self.bytes), self.dirs, if self.dirs == 1 { "y" } else { "ies" })
    }
}

/// Remove every `target/` directory of the task's worktrees, measuring each first. Errors
/// on one directory never stop the others.
pub fn remove_target_dirs(task_dir: &Path) -> Removed {
    let mut out = Removed::nothing();
    for dir in task_targets(task_dir) {
        let bytes = dir_bytes(&dir);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {
                out.dirs += 1;
                out.bytes += bytes;
            }
            Err(e) => out.problems.push(format!("{}: {e}", dir.display())),
        }
    }
    out
}

pub fn human_bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MiB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KiB", n as f64 / (1u64 << 10) as f64),
        n => format!("{n} B"),
    }
}

/// The disk line of `sandbar status`: the room left on the data disk and the size of
/// `.sandbar/runs`. Either number may be unknown (`None`), and then it says so.
pub fn disk_line(free: Option<u64>, runs: Option<u64>) -> String {
    let free = match free {
        Some(n) => format!("{} free", human_bytes(n)),
        None => "free space unknown".to_owned(),
    };
    let runs = match runs {
        Some(n) => format!(".sandbar/runs {}", human_bytes(n)),
        None => ".sandbar/runs unknown".to_owned(),
    };
    format!("data disk {free}; {runs}")
}

/// The note the status line carries while the data disk is low, or `None` while it is not.
/// The amount is truncated to hundredths of a GiB so that a value one byte below the floor
/// never reads as the floor itself.
pub fn low_space_note(free: u64) -> Option<String> {
    if free >= LOW_FREE_BYTES {
        return None;
    }
    Some(format!("the data disk is low: {} free (below the {} floor)", gib_hundredths(free), gib_hundredths(LOW_FREE_BYTES)))
}

/// `"9.99 GiB"`: the amount, truncated (never rounded up) to hundredths of a GiB.
fn gib_hundredths(bytes: u64) -> String {
    let h = bytes.saturating_mul(100) / (1 << 30);
    format!("{}.{:02} GiB", h / 100, h % 100)
}

/// The last line of `sandbar status`. A low data disk is said in the status line, and it is
/// said without changing the plane's own verdict: a green plane on a full disk is green, and
/// the person reads the disk sentence on the same line.
pub fn status_line(green: bool, free: Option<u64>) -> String {
    let base = if green { "status: all green" } else { "status: not all green" };
    match free.and_then(low_space_note) {
        Some(note) => format!("{base}; {note}"),
        None => base.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x".repeat(bytes)).unwrap();
    }

    #[test]
    fn a_worktrees_targets_are_its_root_and_its_members_never_a_fetched_crates_source() {
        let d = crate::test_dir("disk-targets");
        write(&d.join("ws/app/Cargo.toml"), 10);
        write(&d.join("ws/app/target/debug/x"), 100);
        write(&d.join("ws/app/control/Cargo.toml"), 10);
        write(&d.join("ws/app/control/target/x"), 10);
        write(&d.join("ws/app/ui/Cargo.toml"), 10);
        write(&d.join("ws/app/ui/target/release/x"), 20);
        write(&d.join("ws/app/src/x.rs"), 5);
        // A crate's own source tree called `target` (a fetched registry crate) is not build
        // output: it is never touched.
        write(&d.join("ws/app/home/.cargo/registry/src/cc-1.11.3/src/target/lib.rs"), 7);
        let mut found: Vec<String> = worktree_targets(&d.join("ws/app")).into_iter().map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().into_owned()).collect();
        found.sort();
        assert_eq!(found, vec!["ws/app/control/target", "ws/app/target", "ws/app/ui/target"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_tasks_targets_are_its_worktrees_in_both_layouts_and_never_its_logs_or_agent_state() {
        let d = crate::test_dir("disk-task-targets");
        // Today's layout: the worktrees are the task directory's own children.
        write(&d.join("261203-abcd/261203-abcd-app/Cargo.toml"), 10);
        write(&d.join("261203-abcd/261203-abcd-app/target/x"), 40);
        // The older layout: the worktree is a child of `run/`.
        write(&d.join("261201-efgh/run/261201-efgh-lib/Cargo.toml"), 10);
        write(&d.join("261201-efgh/run/261201-efgh-lib/target/x"), 50);
        // The run directory's logs, and the agent state's own cargo home.
        write(&d.join("261201-efgh/run/verify_x.stdout.log"), 5);
        write(&d.join("261201-efgh/run/state/agent-1/home/.cargo/registry/src/cc/src/target/lib.rs"), 7);
        let mut found: Vec<String> = task_targets(&d.join("261203-abcd")).into_iter().chain(task_targets(&d.join("261201-efgh"))).map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().into_owned()).collect();
        found.sort();
        assert_eq!(found, vec!["261201-efgh/run/261201-efgh-lib/target", "261203-abcd/261203-abcd-app/target"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_tasks_measured_trees_are_swept_with_its_worktrees_and_nothing_else_under_their_directory_is() {
        let d = crate::test_dir("disk-task-targets-measured");
        let task = d.join("261213-abcd");
        let measured = task.join(crate::types::MEASURED_TREES_DIR);
        write(&task.join("261213-abcd-app/Cargo.toml"), 10);
        write(&task.join("261213-abcd-app/target/x"), 40);
        write(&measured.join("261213-abcd-app.measured/Cargo.toml"), 10);
        write(&measured.join("261213-abcd-app.measured/target/x"), 60);
        write(&measured.join("261213-abcd-app.measured/ui/Cargo.toml"), 10);
        write(&measured.join("261213-abcd-app.measured/ui/target/x"), 5);
        write(&measured.join("261213-abcd-knowledge.measured/user/guide/target/tasks.md"), 7);
        write(&measured.join("knowledge/user/guide/tasks.md"), 3);
        let mut found: Vec<String> = task_targets(&task).into_iter().map(|p| p.strip_prefix(&d).unwrap().to_string_lossy().into_owned()).collect();
        found.sort();
        let dir = crate::types::MEASURED_TREES_DIR;
        assert_eq!(
            found,
            vec![
                "261213-abcd/261213-abcd-app/target".to_owned(),
                format!("261213-abcd/{dir}/261213-abcd-app.measured/target"),
                format!("261213-abcd/{dir}/261213-abcd-app.measured/ui/target"),
            ],
            "a measured tree's build output is swept with the task's worktrees, and a guide's own directory called target and a link presented beside the tree are not build output"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn removing_the_build_output_names_what_it_removed_and_leaves_the_source() {
        let d = crate::test_dir("disk-remove");
        write(&d.join("task/app/Cargo.toml"), 5);
        write(&d.join("task/app/target/x"), 100);
        write(&d.join("task/app/control/Cargo.toml"), 5);
        write(&d.join("task/app/control/target/x"), 10);
        write(&d.join("task/app/ui/Cargo.toml"), 5);
        write(&d.join("task/app/ui/target/x"), 20);
        write(&d.join("task/app/src/x.rs"), 5);
        let r = remove_target_dirs(&d.join("task"));
        assert_eq!(r.dirs, 3);
        assert_eq!(r.bytes, 130);
        assert!(r.problems.is_empty(), "{:?}", r.problems);
        assert!(!d.join("task/app/target").exists());
        assert!(!d.join("task/app/ui/target").exists());
        assert!(d.join("task/app/src/x.rs").is_file(), "the source stays");
        assert!(r.line().contains("3 target directories"), "{}", r.line());
        assert_eq!(remove_target_dirs(&d.join("task")), Removed::nothing(), "nothing is left to remove");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_missing_tree_has_no_free_space_and_no_bytes() {
        let d = crate::test_dir("disk-missing");
        assert_eq!(dir_bytes(&d.join("nothing/here")), 0);
        assert!(task_targets(&d.join("nothing/here")).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn free_space_is_read_from_an_existing_ancestor_of_the_data_directory() {
        let d = crate::test_dir("disk-free");
        std::fs::create_dir_all(&d).unwrap();
        let free = free_bytes(&d.join("does/not/exist yet")).expect("the volume under the temp directory answers");
        assert!(free > 0, "a writable volume has room: {free}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_free_space_sentence_appears_only_below_the_floor() {
        assert_eq!(low_space_note(LOW_FREE_BYTES), None, "exactly the floor is not below it");
        assert_eq!(low_space_note(LOW_FREE_BYTES + 1), None);
        assert_eq!(
            low_space_note(LOW_FREE_BYTES - 1).as_deref(),
            Some("the data disk is low: 9.99 GiB free (below the 10.00 GiB floor)"),
            "one byte below the floor is below it, and never reads as the floor"
        );
        assert_eq!(low_space_note(0).as_deref(), Some("the data disk is low: 0.00 GiB free (below the 10.00 GiB floor)"));
        assert_eq!(status_line(true, Some(LOW_FREE_BYTES)), "status: all green");
        assert_eq!(status_line(false, Some(LOW_FREE_BYTES)), "status: not all green");
        assert_eq!(
            status_line(true, Some(8 * (1 << 30))),
            "status: all green; the data disk is low: 8.00 GiB free (below the 10.00 GiB floor)"
        );
        assert_eq!(status_line(true, None), "status: all green", "an unreadable volume is not called low");
    }

    #[test]
    fn the_disk_line_shows_the_room_and_the_runs_size() {
        assert_eq!(disk_line(Some(66 * (1 << 30)), Some(49 * (1 << 30))), "data disk 66.0 GiB free; .sandbar/runs 49.0 GiB");
        assert_eq!(disk_line(None, None), "data disk free space unknown; .sandbar/runs unknown");
        assert_eq!(human_bytes(3000), "2.9 KiB");
    }
}
