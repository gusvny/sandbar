//! The Add project sheet's decisions, as pure functions: what a folder holds (the git
//! repositories directly under it, with their current branch and whether they have
//! commits), the minimal sandbar.project written for a folder that has none, how a
//! refusal from the control plane is explained and what is offered next. The one
//! function that touches the disk (`write_new`) never overwrites a file.

use std::path::{Path, PathBuf};

/// One git repository directly under the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoDir {
    pub id: String,
    /// The current branch (`main`), empty when detached.
    pub branch: String,
    /// The repository has at least one commit (HEAD resolves).
    pub has_commits: bool,
}

/// What the folder holds, for the Add project sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    /// The name sandbar gives the project: the folder's own name.
    pub name: String,
    pub repos: Vec<RepoDir>,
    /// `sandbar.project` (a file or a link) already sits in the folder.
    pub has_project_file: bool,
}

impl Folder {
    /// A project file can be written here: nothing there yet, and at least one repository
    /// with commits.
    pub fn can_create(&self) -> bool {
        !self.has_project_file && !self.name.is_empty() && self.repos.iter().any(|r| r.has_commits)
    }

    /// The repositories the file names, in directory order.
    pub fn usable_repos(&self) -> Vec<&RepoDir> {
        self.repos.iter().filter(|r| r.has_commits).collect()
    }
}

/// Look at a folder: its direct subdirectories that are git repositories, the current
/// branch of each, whether each has commits, and whether sandbar.project is there. Reads
/// `.git` directly (no git command), so it works wherever the front-end runs.
pub fn examine(folder: &Path) -> Result<Folder, String> {
    let meta = std::fs::metadata(folder).map_err(|e| format!("{} does not exist: {e}", folder.display()))?;
    if !meta.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    let name = folder.file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
    let mut repos = Vec::new();
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder).map_err(|e| format!("{} cannot be read: {e}", folder.display()))?.flatten().map(|e| e.path()).collect();
    entries.sort();
    for dir in entries {
        if !dir.is_dir() {
            continue;
        }
        let Some(id) = dir.file_name().and_then(|n| n.to_str()) else { continue };
        let git = dir.join(".git");
        if !git.exists() {
            continue;
        }
        let (branch, has_commits) = head_of(&git);
        repos.push(RepoDir { id: id.to_owned(), branch, has_commits });
    }
    let has_project_file = std::fs::symlink_metadata(folder.join("sandbar.project")).is_ok();
    Ok(Folder { path: folder.to_path_buf(), name, repos, has_project_file })
}

/// `(branch, has commits)` from a `.git` directory: HEAD's `ref: refs/heads/x` resolving to
/// a ref, or a detached sha. A `.git` file (a worktree) counts as having commits.
fn head_of(git: &Path) -> (String, bool) {
    if git.is_file() {
        return (String::new(), true);
    }
    let Ok(head) = std::fs::read_to_string(git.join("HEAD")) else { return (String::new(), false) };
    let head = head.trim();
    if let Some(r) = head.strip_prefix("ref: ") {
        let branch = r.trim_start_matches("refs/heads/").to_owned();
        let resolved = git.join(r).exists() || std::fs::read_to_string(git.join("packed-refs")).map(|p| p.lines().any(|l| l.ends_with(r))).unwrap_or(false);
        (branch, resolved)
    } else {
        (String::new(), head.len() == 40)
    }
}

/// The minimal sandbar.project for a folder: the folder's name, one repository per git
/// subdirectory with commits (its current branch, fast-forward), the developer role, no
/// knowledges, no history.
pub fn content(f: &Folder) -> String {
    let mut out = format!("# Written by sandbar's Add project for {}.\nversion = 1\nname = {:?}\n\n", f.path.display(), f.name);
    let mut repos: Vec<&RepoDir> = f.usable_repos();
    repos.sort_by(|a, b| a.id.cmp(&b.id));
    for r in repos {
        out.push_str(&format!("\n[[repositories]]\nid = {:?}\nbranch = {:?}\nmode = \"fast-forward\"\n", r.id, if r.branch.is_empty() { "main" } else { &r.branch }));
    }
    out.push_str("\n[roles.developer]\nagent = \"pi\"\nmodel = \"deepseek-v4-flash\"\npermission = \"workspace-write\"\n");
    out
}

/// Where the file goes: into the first usable repository (the server wants it to travel
/// with a repository), with a link at the folder's root.
pub fn destinations(f: &Folder) -> Option<(PathBuf, PathBuf)> {
    let first = f.usable_repos().first()?.id.clone();
    let file = f.path.join(&first).join("sandbar.project");
    let link = f.path.join("sandbar.project");
    Some((file, link))
}

/// Write the file into the repository and link it from the folder's root. Never
/// overwrites: an existing file or link is an error, and nothing is written then.
pub fn write_new(f: &Folder) -> Result<(), String> {
    let Some((file, link)) = destinations(f) else { return Err("no repository with commits in the folder".into()) };
    if std::fs::symlink_metadata(&link).is_ok() {
        return Err(format!("{} already exists; sandbar does not overwrite it", link.display()));
    }
    if std::fs::symlink_metadata(&file).is_ok() {
        return Err(format!("{} already exists; sandbar does not overwrite it", file.display()));
    }
    std::fs::write(&file, content(f)).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    // The link is relative to the folder, so the folder can be moved.
    let target = PathBuf::from(&f.usable_repos().first().unwrap().id).join("sandbar.project");
    if let Err(e) = std::os::unix::fs::symlink(&target, &link) {
        let _ = std::fs::remove_file(&file);
        return Err(format!("cannot link {} to {}: {e}", link.display(), target.display()));
    }
    Ok(())
}

/// What the sheet says and offers after the control plane refused a folder, from the
/// refusal's code and what the folder holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// No sandbar.project in the folder and it holds a repository: offer to create one.
    OfferCreate(Folder),
    /// A folder with no repository: a named explanation, no file.
    NoRepository(Folder),
    /// The file is there but sandbar refused it (or the folder is unusable): show the reason.
    Refused(String),
}

/// Whether a refusal means "no sandbar.project the control plane could use" (so the
/// folder is worth examining for the create offer). The control plane wraps its checks as
/// `project-refused` with the check's name leading the message.
pub fn is_missing_file(code: &str, message: &str) -> bool {
    let check = message.split(':').next().unwrap_or("").trim();
    matches!(if code == "project-refused" { check } else { code }, "project-link" | "project-file-missing" | "workspace")
}

pub fn next_step(code: &str, message: &str, folder: &Path) -> Next {
    let check = message.split(':').next().unwrap_or("").trim();
    match if code == "project-refused" { check } else { code } {
        "project-link" | "project-file-missing" | "workspace" => match examine(folder) {
            Ok(f) if f.can_create() => Next::OfferCreate(f),
            Ok(f) if f.has_project_file => Next::Refused(message.to_owned()),
            Ok(f) => Next::NoRepository(f),
            Err(e) => Next::Refused(e),
        },
        _ => Next::Refused(message.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_repo(dir: &Path, branch: &str, commit: bool) {
        let git = dir.join(".git");
        std::fs::create_dir_all(git.join("refs/heads")).unwrap();
        if commit {
            let r = git.join("refs/heads").join(branch);
            std::fs::create_dir_all(r.parent().unwrap()).unwrap();
            std::fs::write(r, "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        }
        std::fs::write(git.join("HEAD"), format!("ref: refs/heads/{branch}\n")).unwrap();
        std::fs::write(dir.join("README.md"), "x\n").unwrap();
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sandbar-projectfile-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_folder_is_examined_and_its_file_written_once() {
        let root = scratch("ok");
        git_repo(&root.join("alpha"), "main", true);
        git_repo(&root.join("beta"), "feature/x", true);
        git_repo(&root.join("empty"), "main", false);
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("notes.txt"), "n").unwrap();
        let f = examine(&root).unwrap();
        assert_eq!(f.name, root.file_name().unwrap().to_str().unwrap());
        assert_eq!(f.repos.iter().map(|r| (r.id.as_str(), r.branch.as_str(), r.has_commits)).collect::<Vec<_>>(), vec![("alpha", "main", true), ("beta", "feature/x", true), ("empty", "main", false)]);
        assert!(f.can_create() && !f.has_project_file);
        assert_eq!(f.usable_repos().len(), 2, "a repository without commits is not declared");
        let text = content(&f);
        assert!(text.starts_with("# Written by sandbar's Add project for"));
        assert!(text.contains("version = 1\n"));
        assert!(text.contains("[[repositories]]\nid = \"alpha\"\nbranch = \"main\"\nmode = \"fast-forward\"\n"));
        assert!(text.contains("branch = \"feature/x\""));
        assert!(!text.contains("\"empty\""));
        assert!(text.contains("[roles.developer]\nagent = \"pi\"\nmodel = \"deepseek-v4-flash\"\npermission = \"workspace-write\"\n"));
        assert!(!text.contains("knowledges") && !text.contains("history_as_knowledge"));
        assert!(text.contains(&format!("\nname = {:?}\n", f.name)), "the name is the folder's, quoted");
        // Write: the file lands in the first repository and the root links to it.
        write_new(&f).unwrap();
        let (file, link) = destinations(&f).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        assert_eq!(std::fs::read_link(&link).unwrap(), PathBuf::from("alpha/sandbar.project"));
        assert_eq!(std::fs::read_to_string(&link).unwrap(), text);
        // Never twice, never over a file.
        let again = examine(&root).unwrap();
        assert!(again.has_project_file && !again.can_create());
        assert!(write_new(&again).unwrap_err().contains("does not overwrite"));
        assert!(std::fs::read_to_string(&link).unwrap() == text, "untouched");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_without_a_repository_explains_and_writes_nothing() {
        let root = scratch("none");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        let f = examine(&root).unwrap();
        assert!(f.repos.is_empty() && !f.can_create());
        assert!(destinations(&f).is_none());
        assert!(write_new(&f).is_err());
        assert!(!root.join("sandbar.project").exists());
        assert_eq!(content(&f).matches("[[repositories]]").count(), 0);
        assert!(examine(&root.join("nope")).unwrap_err().contains("does not exist"));
        // A detached HEAD counts as commits with an empty branch; the file says main then.
        git_repo(&root.join("detached"), "main", false);
        std::fs::write(root.join("detached/.git/HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        let f = examine(&root).unwrap();
        assert!(f.repos[0].has_commits && f.repos[0].branch.is_empty());
        assert!(content(&f).contains("branch = \"main\""));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_refusal_decides_what_is_offered() {
        let root = scratch("next");
        assert!(matches!(next_step("project-link", "missing", &root), Next::NoRepository(_)), "no repository: the explanation");
        assert!(matches!(next_step("repository-git", "no commits", &root), Next::Refused(m) if m == "no commits"), "other refusals show their reason");
        git_repo(&root.join("app"), "main", true);
        let f = match next_step("project-link", "missing", &root) {
            Next::OfferCreate(f) => f,
            other => panic!("{other:?}"),
        };
        assert_eq!(f.repos[0].id, "app");
        write_new(&f).unwrap();
        assert!(matches!(next_step("project-link", "a regular file", &root), Next::Refused(m) if m == "a regular file"), "a file that is there is not replaced");
        assert!(matches!(next_step("project-link", "missing", &root.join("nope")), Next::Refused(_)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
