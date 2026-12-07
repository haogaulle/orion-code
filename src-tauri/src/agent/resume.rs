//! Keeping Claude Code sessions resumable when their working directory changes.
//!
//! Claude Code stores a session's transcript under
//! `<config>/projects/<sanitised cwd>/<session id>.jsonl` and `--resume` only
//! looks in the folder of the current directory. When a worktree is moved (or
//! moved) its sessions get a new cwd, so before resuming we
//! copy the transcript into the new project folder.

use std::path::{Path, PathBuf};

/// Where Claude Code keeps its per-project transcripts.
pub fn claude_projects_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
        .map(|d| d.join("projects"))
}

/// Claude Code's folder name for a working directory: every character other
/// than an ASCII letter or digit becomes `-`. Longer names are shortened with
/// a hash we can't reproduce, so those return `None`.
pub fn project_folder(cwd: &str) -> Option<String> {
    let name: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    (name.len() <= 200).then_some(name)
}

/// The directory as the CLI will see it (symlinks resolved, like `process.cwd()`).
fn real_cwd(cwd: &str) -> String {
    if cfg!(windows) {
        return cwd.replace('/', "\\");
    }
    std::fs::canonicalize(cwd).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| cwd.to_string())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Resume {
    /// The transcript is where the CLI will look (or we can't tell where that is).
    Ready,
    /// The transcript was copied from another project folder.
    Copied,
    /// No transcript with this id exists anywhere: resuming would fail.
    Missing,
}

/// Make sure `claude --resume <id>` run in `cwd` finds the session.
pub fn prepare(projects: &Path, cwd: &str, id: &str) -> Resume {
    let file = format!("{id}.jsonl");
    let target_dir = project_folder(&real_cwd(cwd)).map(|f| projects.join(f));
    if target_dir.as_ref().is_some_and(|d| d.join(&file).is_file()) {
        return Resume::Ready;
    }
    let found = std::fs::read_dir(projects)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join(&file))
        .find(|p| p.is_file());
    match (found, target_dir) {
        (None, _) => Resume::Missing,
        // The folder name is hashed: leave it to the CLI.
        (Some(_), None) => Resume::Ready,
        (Some(src), Some(dir)) => {
            let copied = std::fs::create_dir_all(&dir).and_then(|_| std::fs::copy(&src, dir.join(&file)));
            match copied {
                Ok(_) => {
                    // Sub-agent transcripts etc. live in a folder named after the session.
                    if let Some(extra) = src.parent().map(|p| p.join(id)).filter(|p| p.is_dir()) {
                        let _ = copy_dir(&extra, &dir.join(id));
                    }
                    Resume::Copied
                }
                Err(e) => {
                    log::warn!("copying Claude transcript {} failed: {e}", src.display());
                    Resume::Ready
                }
            }
        }
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let dest = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &dest)?;
        } else if !dest.exists() {
            std::fs::copy(e.path(), dest)?;
        }
    }
    Ok(())
}

/// Whether CLI output says the session to resume doesn't exist.
pub fn is_missing_session_error(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("no conversation found")
        || (t.contains("conversation") && t.contains("not found"))
        || (t.contains("session") && (t.contains("not found") || t.contains("unknown session")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_follow_claude_code() {
        assert_eq!(project_folder("/home/u/my repo").as_deref(), Some("-home-u-my-repo"));
        assert_eq!(project_folder("C:\\src\\app.wt").as_deref(), Some("C--src-app-wt"));
        assert_eq!(project_folder(&"a".repeat(201)), None);
    }

    #[test]
    fn copies_transcript_to_the_new_folder() {
        let root = std::env::temp_dir().join(format!("orion-resume-{}", crate::store::new_id()));
        let projects = root.join("projects");
        let old = root.join("old");
        let new = root.join("new");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        let cwd = |p: &Path| p.to_string_lossy().into_owned();

        assert_eq!(prepare(&projects, &cwd(&new), "abc"), Resume::Missing);

        let old_dir = projects.join(project_folder(&real_cwd(&cwd(&old))).unwrap());
        std::fs::create_dir_all(old_dir.join("abc").join("subagents")).unwrap();
        std::fs::write(old_dir.join("abc.jsonl"), "{}\n").unwrap();
        std::fs::write(old_dir.join("abc").join("subagents").join("x.jsonl"), "{}\n").unwrap();
        assert_eq!(prepare(&projects, &cwd(&old), "abc"), Resume::Ready);

        assert_eq!(prepare(&projects, &cwd(&new), "abc"), Resume::Copied);
        let new_dir = projects.join(project_folder(&real_cwd(&cwd(&new))).unwrap());
        assert!(new_dir.join("abc.jsonl").is_file());
        assert!(new_dir.join("abc").join("subagents").join("x.jsonl").is_file());
        assert_eq!(prepare(&projects, &cwd(&new), "abc"), Resume::Ready);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn recognises_missing_session_errors() {
        assert!(is_missing_session_error("No conversation found with session ID: 1234"));
        assert!(!is_missing_session_error("API Error: 500"));
    }
}
