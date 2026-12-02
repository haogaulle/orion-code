use super::{current_branch, git};
use crate::bail;
use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BranchInfo {
    pub name: String,
    /// Full ref name, e.g. refs/heads/main.
    pub full_ref: String,
    /// "local" | "remote" | "tag"
    pub kind: String,
    pub remote: Option<String>,
    pub head: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub gone: bool,
    pub is_current: bool,
    /// Path of a worktree that has this branch checked out (other than the current one).
    pub worktree: Option<String>,
    pub date: i64,
    pub subject: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BranchList {
    pub current: Option<String>,
    pub head: Option<String>,
    pub branches: Vec<BranchInfo>,
    pub remotes: Vec<String>,
}

fn parse_track(track: &str) -> (u32, u32, bool) {
    // e.g. "[ahead 2, behind 3]" or "[gone]"
    let gone = track.contains("gone");
    let num = |key: &str| -> u32 {
        track
            .find(key)
            .and_then(|i| track[i + key.len()..].trim_start().split(|c: char| !c.is_ascii_digit()).next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    };
    (num("ahead"), num("behind"), gone)
}

pub fn list(repo: &Path) -> Result<BranchList> {
    let fmt = "%(refname)%1f%(refname:short)%1f%(objectname:short)%1f%(upstream:short)%1f%(upstream:track)%1f%(HEAD)%1f%(worktreepath)%1f%(committerdate:unix)%1f%(*committerdate:unix)%1f%(contents:subject)";
    let out = git(repo, &["for-each-ref", &format!("--format={fmt}"), "refs/heads", "refs/remotes", "refs/tags"])?;
    let me = crate::proc::norm(super::toplevel(repo).unwrap_or_default());
    let mut branches = Vec::new();
    for line in out.lines() {
        let f: Vec<&str> = line.split('\u{1f}').collect();
        if f.len() < 10 {
            continue;
        }
        let full = f[0];
        if full.ends_with("/HEAD") {
            continue;
        }
        let (kind, remote) = if full.starts_with("refs/heads/") {
            ("local", None)
        } else if let Some(rest) = full.strip_prefix("refs/remotes/") {
            ("remote", rest.split('/').next().map(String::from))
        } else {
            ("tag", None)
        };
        let (ahead, behind, gone) = parse_track(f[4]);
        let wt = Some(crate::proc::norm(f[6])).filter(|p| !f[6].is_empty() && *p != me);
        let date = f[7].parse().ok().or_else(|| f[8].parse().ok()).unwrap_or(0);
        branches.push(BranchInfo {
            name: f[1].to_string(),
            full_ref: full.to_string(),
            kind: kind.into(),
            remote,
            head: f[2].to_string(),
            upstream: Some(f[3].to_string()).filter(|s| !s.is_empty()),
            ahead,
            behind,
            gone,
            is_current: f[5] == "*",
            worktree: wt,
            date,
            subject: f[9].to_string(),
        });
    }
    let remotes = git(repo, &["remote"])?.lines().map(String::from).collect();
    let head = git(repo, &["rev-parse", "--short", "HEAD"]).ok().map(|s| s.trim().to_string());
    Ok(BranchList { current: current_branch(repo), head, branches, remotes })
}

/// Branch / history operations exposed to the UI.
#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum GitAction {
    Checkout { branch: String },
    CheckoutRemote { remote_branch: String, local_name: String },
    CheckoutCommit { hash: String },
    CreateBranch { name: String, start: Option<String>, checkout: bool },
    RenameBranch { old: String, new: String },
    DeleteBranch { name: String, force: bool },
    DeleteRemoteBranch { remote: String, name: String },
    SetUpstream { branch: String, upstream: String },
    Merge { branch: String, no_ff: bool },
    Rebase { onto: String },
    CherryPick { hash: String },
    Revert { hash: String },
    Reset { hash: String, mode: String },
    CreateTag { name: String, hash: String, message: Option<String> },
    DeleteTag { name: String },
    Fetch { prune: bool },
    Pull { rebase: bool },
    Push { branch: Option<String>, set_upstream: bool, force: bool },
    AbortMerge,
    AbortRebase,
    /// Stage the resolved conflicts and continue the merge / rebase / cherry-pick / revert.
    /// `message`: the commit message to use instead of git's prepared one.
    ContinueOp { message: Option<String> },
    /// Skip the commit a rebase / cherry-pick / revert stopped on.
    SkipOp,
    /// Abort whichever of those is in progress.
    AbortOp,
    /// "mark" (stage as edited), "ours" or "theirs" for these conflicted paths.
    ResolveConflict { files: Vec<String>, side: String },
    Stash { message: Option<String> },
    StashPop,
    CommitAll { message: String },
    /// Commit only these paths (relative to the repo; include a rename's old path too).
    /// Anything else, staged or not, stays as it is.
    Commit { message: String, files: Vec<String> },
    Discard { files: Vec<String> },
}

fn valid_ref_name(repo: &Path, name: &str) -> Result<()> {
    if name.trim().is_empty() || !super::git_ok(repo, &["check-ref-format", "--branch", name]) {
        bail!("无效的分支名: {name}");
    }
    Ok(())
}

/// `git commit --only` on `files`. Untracked files are added first; tracked
/// changes (deletions included) are taken from the working tree by `--only`.
/// Paths go through a pathspec file, so a long selection cannot overflow the
/// command line, and are literal, so names with `*` or `:` mean themselves.
fn commit_paths(repo: &Path, message: &str, files: &[String]) -> Result<String> {
    let spec = |paths: &[&String]| {
        let mut buf = Vec::new();
        for f in paths {
            buf.extend_from_slice(b":(literal)");
            buf.extend_from_slice(f.as_bytes());
            buf.push(0);
        }
        buf
    };
    let tmp = std::env::temp_dir().join(format!("orion-pathspec-{}", crate::store::new_id()));
    let res = (|| {
        let arg = format!("--pathspec-from-file={}", tmp.display());
        // `git add` refuses paths that are gone from both the index and the disk.
        let present: Vec<&String> = files.iter().filter(|f| std::fs::symlink_metadata(repo.join(f.as_str())).is_ok()).collect();
        if !present.is_empty() {
            std::fs::write(&tmp, spec(&present))?;
            git(repo, &["add", "-A", &arg, "--pathspec-file-nul"])?;
        }
        std::fs::write(&tmp, spec(&files.iter().collect::<Vec<_>>()))?;
        git(repo, &["commit", "-m", message, "--only", &arg, "--pathspec-file-nul"])
    })();
    let _ = std::fs::remove_file(&tmp);
    res
}

pub fn run(repo: &Path, action: GitAction) -> Result<String> {
    use GitAction::*;
    let out = match action {
        Checkout { branch } => git(repo, &["switch", &branch])?,
        CheckoutRemote { remote_branch, local_name } => {
            valid_ref_name(repo, &local_name)?;
            git(repo, &["switch", "-c", &local_name, "--track", &remote_branch])?
        }
        CheckoutCommit { hash } => git(repo, &["switch", "--detach", &hash])?,
        CreateBranch { name, start, checkout } => {
            valid_ref_name(repo, &name)?;
            let start = start.unwrap_or_else(|| "HEAD".into());
            if checkout {
                git(repo, &["switch", "-c", &name, &start])?
            } else {
                git(repo, &["branch", &name, &start])?
            }
        }
        RenameBranch { old, new } => {
            valid_ref_name(repo, &new)?;
            git(repo, &["branch", "-m", &old, &new])?
        }
        DeleteBranch { name, force } => git(repo, &["branch", if force { "-D" } else { "-d" }, &name])?,
        DeleteRemoteBranch { remote, name } => git(repo, &["push", &remote, "--delete", &name])?,
        SetUpstream { branch, upstream } => git(repo, &["branch", &format!("--set-upstream-to={upstream}"), &branch])?,
        Merge { branch, no_ff } => {
            let mut args = vec!["merge", "--no-edit"];
            if no_ff {
                args.push("--no-ff");
            }
            args.push(&branch);
            git(repo, &args)?
        }
        Rebase { onto } => git(repo, &["rebase", &onto])?,
        CherryPick { hash } => git(repo, &["cherry-pick", &hash])?,
        Revert { hash } => git(repo, &["revert", "--no-edit", &hash])?,
        Reset { hash, mode } => {
            let flag = match mode.as_str() {
                "soft" => "--soft",
                "hard" => "--hard",
                _ => "--mixed",
            };
            git(repo, &["reset", flag, &hash])?
        }
        CreateTag { name, hash, message } => match message.filter(|m| !m.trim().is_empty()) {
            Some(m) => git(repo, &["tag", "-a", &name, "-m", &m, &hash])?,
            None => git(repo, &["tag", &name, &hash])?,
        },
        DeleteTag { name } => git(repo, &["tag", "-d", &name])?,
        Fetch { prune } => {
            let mut args = vec!["fetch", "--all", "--tags"];
            if prune {
                args.push("--prune");
            }
            git(repo, &args)?
        }
        Pull { rebase } => git(repo, &["pull", if rebase { "--rebase" } else { "--ff-only" }])?,
        Push { branch, set_upstream, force } => {
            let branch = match branch.or_else(|| current_branch(repo)) {
                Some(b) => b,
                None => bail!("当前处于分离 HEAD 状态，无法推送"),
            };
            let mut args = vec!["push"];
            if force {
                args.push("--force-with-lease");
            }
            if set_upstream {
                args.push("-u");
            }
            args.push("origin");
            args.push(&branch);
            git(repo, &args)?
        }
        AbortMerge => git(repo, &["merge", "--abort"])?,
        AbortRebase => git(repo, &["rebase", "--abort"])?,
        ContinueOp { message } => super::op::continue_op(repo, message)?,
        SkipOp => super::op::skip(repo)?,
        AbortOp => super::op::abort(repo)?,
        ResolveConflict { files, side } => {
            super::op::resolve(repo, &files, &side)?;
            String::new()
        }
        Stash { message } => match message {
            Some(m) => git(repo, &["stash", "push", "-u", "-m", &m])?,
            None => git(repo, &["stash", "push", "-u"])?,
        },
        StashPop => git(repo, &["stash", "pop"])?,
        CommitAll { message } => {
            if message.trim().is_empty() {
                bail!("提交信息不能为空");
            }
            git(repo, &["add", "-A"])?;
            git(repo, &["commit", "-m", &message])?
        }
        Commit { message, files } => {
            if message.trim().is_empty() {
                bail!("提交信息不能为空");
            }
            if files.is_empty() {
                bail!("没有选择要提交的文件");
            }
            commit_paths(repo, &message, &files)?
        }
        Discard { files } => {
            for f in &files {
                let tracked = super::git_ok(repo, &["ls-files", "--error-unmatch", "--", f]);
                if tracked {
                    if super::has_head(repo) {
                        git(repo, &["restore", "--source=HEAD", "--staged", "--worktree", "--", f])?;
                    } else {
                        git(repo, &["rm", "--cached", "-q", "--", f])?;
                    }
                } else {
                    let p = repo.join(f);
                    if p.is_dir() {
                        std::fs::remove_dir_all(&p)?;
                    } else if p.exists() {
                        std::fs::remove_file(&p)?;
                    }
                }
            }
            String::new()
        }
    };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_takes_only_the_selected_files() {
        let dir = std::env::temp_dir().join(format!("orion-commit-sel-{}", crate::store::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| git(&dir, args).unwrap();
        g(&["init", "-q"]);
        g(&["config", "user.email", "t@example.com"]);
        g(&["config", "user.name", "t"]);
        for f in ["a", "b", "c", "keep"] {
            std::fs::write(dir.join(f), format!("{f} one\n")).unwrap();
        }
        g(&["add", "-A"]);
        g(&["commit", "-q", "-m", "init"]);
        std::fs::write(dir.join("a"), "two\n").unwrap();
        std::fs::remove_file(dir.join("b")).unwrap();
        g(&["mv", "c", "d"]);
        std::fs::write(dir.join("new*"), "new\n").unwrap();
        std::fs::write(dir.join("keep"), "changed\n").unwrap();
        std::fs::write(dir.join("other"), "untracked\n").unwrap();
        let files = ["a", "b", "c", "d", "new*"].map(String::from).to_vec();
        run(&dir, GitAction::Commit { message: "sel".into(), files }).unwrap();
        let committed = g(&["show", "--name-status", "--format=", "-M", "HEAD"]);
        assert!(committed.contains("M\ta"));
        assert!(committed.contains("D\tb"));
        assert!(committed.contains("R100\tc\td"));
        assert!(committed.contains("A\tnew*"));
        assert!(!committed.contains("keep"));
        let left = g(&["status", "--porcelain"]);
        assert_eq!(left.lines().collect::<Vec<_>>(), [" M keep", "?? other"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
