//! PROTOTYPE: directory links for "workspace = folder of links to centrally
//! stored worktrees". A junction on Windows (no Developer Mode or admin needed,
//! unlike a directory symlink), a symlink elsewhere. Not wired into the app yet;
//! the tests pin down the filesystem and git behaviour the design relies on.
#![allow(dead_code)]

use std::io;
use std::path::Path;

/// Create a directory link at `link` pointing to the existing directory `target`.
pub fn create_dir_link(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        // Prototype only: a real implementation would use the `junction` crate
        // instead of shelling out to cmd.
        let win = |p: &Path| p.to_string_lossy().replace('/', "\\");
        let out = crate::proc::command("cmd").args(["/C", "mklink", "/J"]).arg(win(link)).arg(win(target)).output()?;
        if out.status.success() {
            Ok(())
        } else {
            let msg = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            Err(io::Error::new(io::ErrorKind::Other, msg.trim().to_string()))
        }
    }
}

/// Whether `p` itself is a directory link (not followed).
pub fn is_dir_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

/// Remove the link at `link` only; the directory it points to is untouched.
pub fn remove_dir_link(link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::remove_file(link)
    }
    #[cfg(windows)]
    {
        // A junction (or directory symlink) is removed like an empty directory.
        std::fs::remove_dir(link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("orion-link-{}", crate::store::new_id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// central/feat (the "worktree") and ws/app -> central/feat.
    fn setup() -> (PathBuf, PathBuf, PathBuf) {
        let root = tmp();
        let target = root.join("central").join("feat");
        fs::create_dir_all(target.join("src")).unwrap();
        fs::write(target.join("src").join("marker.txt"), "hello").unwrap();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        let link = ws.join("app");
        create_dir_link(&target, &link).unwrap();
        (root, target, link)
    }

    #[test]
    fn link_reads_through_and_resolves_to_target() {
        let (root, target, link) = setup();
        // files.rs and the file index decide by these two answers
        assert!(is_dir_link(&link), "a junction/symlink should report is_symlink()");
        assert!(fs::metadata(&link).unwrap().is_dir(), "following the link should give a directory");
        assert_eq!(fs::read_to_string(link.join("src").join("marker.txt")).unwrap(), "hello");
        // writes through the link land in the target
        fs::write(link.join("src").join("new.txt"), "x").unwrap();
        assert!(target.join("src").join("new.txt").exists());
        // canonical paths agree, so worktrees::same_path() treats them as one
        assert_eq!(fs::canonicalize(&link).unwrap(), fs::canonicalize(&target).unwrap());
        assert!(crate::worktrees::same_path(&crate::proc::norm(&link), &crate::proc::norm(&target)));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_link_or_workspace_keeps_target() {
        let (root, target, link) = setup();
        remove_dir_link(&link).unwrap();
        assert!(!link.exists() && !is_dir_link(&link));
        assert!(target.join("src").join("marker.txt").exists());

        // deleting the whole workspace folder must not descend into the link
        create_dir_link(&target, &link).unwrap();
        fs::remove_dir_all(link.parent().unwrap()).unwrap();
        assert!(target.join("src").join("marker.txt").exists(), "remove_dir_all followed the link");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn git_works_through_link_but_reports_the_real_path() {
        let root = tmp();
        let repo = root.join("repo");
        fs::create_dir_all(&repo).unwrap();
        crate::git::git(&repo, &["init", "-q", "-b", "main"]).unwrap();
        crate::git::git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]).unwrap();
        let wt = root.join("central").join("feat");
        fs::create_dir_all(wt.parent().unwrap()).unwrap();
        crate::git::git(&repo, &["worktree", "add", "-q", "-b", "feat", &wt.to_string_lossy()]).unwrap();
        let ws = root.join("ws");
        fs::create_dir_all(&ws).unwrap();
        let link = ws.join("app");
        create_dir_link(&wt, &link).unwrap();

        assert_eq!(crate::git::current_branch(&link).as_deref(), Some("feat"));
        let top = crate::git::git(&link, &["rev-parse", "--show-toplevel"]).unwrap();
        let top = top.trim();
        // git names the real worktree, never the link: string prefix checks
        // such as agent::inside() against the workspace folder won't match.
        assert!(crate::worktrees::same_path(top, &crate::proc::norm(&wt)), "{top}");
        assert_ne!(crate::proc::norm(top), crate::proc::norm(&link));
        // git's own worktree list also shows only the real location
        let list = crate::git::worktrees(&repo).unwrap();
        assert!(list.iter().any(|w| crate::worktrees::same_path(&w.path, &crate::proc::norm(&wt))));
        let _ = fs::remove_dir_all(&root);
    }
}
