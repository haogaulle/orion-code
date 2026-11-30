//! Git operations via the `git` CLI (fast, and fully supports worktrees).

pub mod branches;
pub mod diff;
pub mod graph;
pub mod log;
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

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    pub path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_main: bool,
    pub locked: bool,
    pub prunable: bool,
}

pub fn worktrees(path: &Path) -> Result<Vec<WorktreeInfo>> {
    let out = git(path, &["worktree", "list", "--porcelain"])?;
    let mut list = Vec::new();
    for (i, block) in out.split("\n\n").enumerate() {
        let mut wt = WorktreeInfo { path: String::new(), branch: None, head: None, is_main: i == 0, locked: false, prunable: false };
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                wt.path = crate::proc::norm(p);
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                wt.head = Some(h.to_string());
            } else if let Some(b) = line.strip_prefix("branch ") {
                wt.branch = Some(b.trim_start_matches("refs/heads/").to_string());
            } else if line.starts_with("locked") {
                wt.locked = true;
            } else if line.starts_with("prunable") {
                wt.prunable = true;
            }
        }
        if !wt.path.is_empty() {
            list.push(wt);
        }
    }
    Ok(list)
}
