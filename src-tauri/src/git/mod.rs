//! Git operations via the `git` CLI (fast, and fully supports worktrees).

pub mod branches;
pub mod diff;
pub mod graph;
pub mod log;
pub mod op;
pub mod status;

use crate::bail;
use crate::error::Result;
use std::path::Path;

/// Run git in `cwd`; returns stdout or an error containing stderr.
pub fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    let out = crate::proc::command("git")
        .current_dir(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if err.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err };
        bail!("git {}: {}", args.first().copied().unwrap_or(""), msg);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Run git in `cwd` with `input` piped to stdin; returns stdout or an error containing stderr.
pub fn git_stdin(cwd: &Path, args: &[&str], input: &str) -> Result<String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = crate::proc::command("git")
        .current_dir(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdin = child.stdin.take();
    let out = std::thread::scope(|s| {
        if let Some(mut pipe) = stdin {
            s.spawn(move || {
                let _ = pipe.write_all(input.as_bytes());
            });
        }
        child.wait_with_output()
    })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if err.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err };
        bail!("git {}: {}", args.first().copied().unwrap_or(""), msg);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Like [`git`] but returns raw bytes (for -z output).
pub fn git_bytes(cwd: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = crate::proc::command("git")
        .current_dir(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    if !out.status.success() {
        bail!("git {}: {}", args.first().copied().unwrap_or(""), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

pub fn git_ok(cwd: &Path, args: &[&str]) -> bool {
    crate::proc::command("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Top-level directory of the repository containing `path`.
pub fn toplevel(path: &Path) -> Result<String> {
    Ok(git(path, &["rev-parse", "--show-toplevel"])?.trim().to_string())
}

pub fn current_branch(path: &Path) -> Option<String> {
    git(path, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn has_head(path: &Path) -> bool {
    git_ok(path, &["rev-parse", "--verify", "--quiet", "HEAD"])
}

pub fn origin_url(path: &Path) -> Option<String> {
    git(path, &["remote", "get-url", "origin"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

#[derive(serde::Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    pub path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_main: bool,
    pub bare: bool,
    pub detached: bool,
    pub locked: bool,
    pub lock_reason: Option<String>,
    pub prunable: bool,
    pub prunable_reason: Option<String>,
}

/// Parse `git worktree list --porcelain` output. The first entry is the main worktree.
pub fn parse_worktrees(out: &str) -> Vec<WorktreeInfo> {
    let reason = |rest: &str| Some(rest.trim().to_string()).filter(|s| !s.is_empty());
    let mut list = Vec::new();
    for block in out.split("\n\n") {
        let mut wt = WorktreeInfo { is_main: list.is_empty(), ..Default::default() };
        for line in block.lines() {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "worktree" => wt.path = crate::proc::norm(rest),
                "HEAD" => wt.head = Some(rest.to_string()),
                "branch" => wt.branch = Some(rest.trim_start_matches("refs/heads/").to_string()),
                "detached" => wt.detached = true,
                "bare" => wt.bare = true,
                "locked" => {
                    wt.locked = true;
                    wt.lock_reason = reason(rest);
                }
                "prunable" => {
                    wt.prunable = true;
                    wt.prunable_reason = reason(rest);
                }
                _ => {}
            }
        }
        if !wt.path.is_empty() {
            list.push(wt);
        }
    }
    list
}

pub fn worktrees(path: &Path) -> Result<Vec<WorktreeInfo>> {
    Ok(parse_worktrees(&git(path, &["worktree", "list", "--porcelain"])?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_worktree_porcelain() {
        let out = "worktree /src/app\nHEAD 1111\nbranch refs/heads/main\n\n\
                   worktree /src/app-feat\nHEAD 2222\nbranch refs/heads/feat/x\nlocked on usb drive\n\n\
                   worktree /tmp/gone\nHEAD 3333\ndetached\nprunable gitdir file points to non-existent location\n\n";
        let l = parse_worktrees(out);
        assert_eq!(l.len(), 3);
        assert!(l[0].is_main && l[0].branch.as_deref() == Some("main"));
        assert!(!l[1].is_main && l[1].locked && l[1].lock_reason.as_deref() == Some("on usb drive"));
        assert_eq!(l[1].branch.as_deref(), Some("feat/x"));
        assert!(l[2].detached && l[2].prunable && l[2].branch.is_none());
        assert!(l[2].prunable_reason.as_deref().unwrap().starts_with("gitdir"));
    }

    #[test]
    fn parses_bare_and_unreasoned_lock() {
        let l = parse_worktrees("worktree /src/repo.git\nbare\n\nworktree /src/wt\nHEAD 1\nbranch refs/heads/a\nlocked\n");
        assert!(l[0].bare && l[0].is_main);
        assert!(l[1].locked && l[1].lock_reason.is_none());
    }
}
