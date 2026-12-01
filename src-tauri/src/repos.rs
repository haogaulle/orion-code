use crate::bail;
use crate::error::Result;
use crate::git;
use crate::store::{now_ms, new_id, Repo, Store};
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncReadExt;

pub fn add_local(store: &Store, path: &str, init: bool) -> Result<Repo> {
    let p = PathBuf::from(path);
    if !p.is_dir() {
        bail!("目录不存在: {path}");
    }
    let top = match git::toplevel(&p) {
        Ok(t) => t,
        Err(_) if init => {
            git::git(&p, &["init"])?;
            git::toplevel(&p)?
        }
        Err(_) => bail!("NOT_A_REPO: {path} 不是 Git 仓库"),
    };
    let top = crate::proc::norm(&top);
    if let Some(existing) = store.read(|d| d.repos.iter().find(|r| r.path == top).cloned()) {
        return Ok(existing);
    }
    let name = Path::new(&top).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| top.clone());
    let repo = Repo { id: new_id(), name, origin_url: git::origin_url(Path::new(&top)), path: top, added_at: now_ms() };
    store.write(|d| {
        d.repos.push(repo.clone());
        Ok(())
    })?;
    Ok(repo)
}

pub fn repo_name_from_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/').trim_end_matches(".git");
    trimmed
        .rsplit(|c| c == '/' || c == ':')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("repo")
        .to_string()
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct CloneProgress<'a> {
    task_id: &'a str,
    line: String,
}

pub async fn clone(app: AppHandle, store: &Store, task_id: String, url: String, dest_parent: Option<String>, name: Option<String>) -> Result<Repo> {
    let url = url.trim().to_string();
    if url.is_empty() {
        bail!("请输入 Git 链接");
    }
    let parent = PathBuf::from(dest_parent.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| store.read(|d| d.settings.clone_root.clone())));
    crate::store::ensure_dir(&parent)?;
    let name = name.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| repo_name_from_url(&url));
    let dest = parent.join(&name);
    if dest.exists() && dest.read_dir().map(|mut d| d.next().is_some()).unwrap_or(false) {
        bail!("目标目录已存在且非空: {}", dest.display());
    }
    let mut child = crate::proc::tokio_command("git")
        .args(["clone", "--progress", &url])
        .arg(&dest)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stderr = child.stderr.take().unwrap();
    let mut buf = [0u8; 4096];
    let mut pending = String::new();
    let mut tail = String::new();
    loop {
        let n = stderr.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        pending.push_str(&String::from_utf8_lossy(&buf[..n]));
        while let Some(i) = pending.find(['\r', '\n']) {
            let line: String = pending.drain(..=i).collect();
            let line = line.trim().to_string();
            if !line.is_empty() {
                tail = line.clone();
                let _ = app.emit("clone-progress", CloneProgress { task_id: &task_id, line });
            }
        }
    }
    let status = child.wait().await?;
    if !status.success() {
        let _ = std::fs::remove_dir_all(&dest);
        bail!("克隆失败: {}", if tail.is_empty() { pending.trim().to_string() } else { tail });
    }
    add_local(store, &dest.to_string_lossy(), false)
}

pub fn remove(store: &Store, id: &str) -> Result<()> {
    let repo_path = store.read(|d| d.repos.iter().find(|r| r.id == id).map(|r| r.path.clone()));
    store.write(|d| {
        if let Some(ws) = d.workspaces.iter().find(|w| w.items.iter().any(|i| i.repo_id == id)) {
            bail!("仓库正在被工作区「{}」使用，请先从工作区移除", ws.name);
        }
        d.repos.retain(|r| r.id != id);
        Ok(())
    })?;
    let id = id.to_string();
    store.drop_sessions(|s| *s == crate::store::Scope::Repo(id.clone()))?;
    // Sessions of the repo's linked worktrees go with it.
    let linked: Vec<String> = repo_path
        .and_then(|rp| {
            let l = crate::git::worktrees(std::path::Path::new(&rp)).ok()?;
            Some(l.into_iter().map(|w| w.path).filter(|p| !crate::worktrees::same_path(p, &rp)).collect())
        })
        .unwrap_or_default();
    store.drop_sessions(|s| matches!(s, crate::store::Scope::Worktree(p) if linked.iter().any(|l| crate::worktrees::same_path(l, p))))
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RepoOverview {
    pub path: String,
    pub exists: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub changes: usize,
    /// "merging" | "rebasing" | "cherry-picking" | "reverting" | None
    pub state: Option<String>,
    pub last_subject: Option<String>,
    pub last_time: Option<i64>,
    pub remotes: Vec<String>,
    pub worktrees: Vec<git::WorktreeInfo>,
}

pub fn overview(path: &Path) -> Result<RepoOverview> {
    if !path.exists() {
        return Ok(RepoOverview {
            path: crate::proc::norm(path),
            exists: false,
            branch: None,
            head: None,
            upstream: None,
            ahead: 0,
            behind: 0,
            changes: 0,
            state: None,
            last_subject: None,
            last_time: None,
            remotes: vec![],
            worktrees: vec![],
        });
    }
    let branch = git::current_branch(path);
    let head = git::git(path, &["rev-parse", "--short", "HEAD"]).ok().map(|s| s.trim().to_string());
    let upstream = git::git(path, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).ok().map(|s| s.trim().to_string());
    let (mut ahead, mut behind) = (0, 0);
    if upstream.is_some() {
        if let Ok(s) = git::git(path, &["rev-list", "--left-right", "--count", "HEAD...@{u}"]) {
            let mut it = s.split_whitespace();
            ahead = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            behind = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        }
    }
    let changes = git::git_bytes(path, &["status", "--porcelain=v1", "-z", "--untracked-files=normal"])
        .map(|b| b.split(|c| *c == 0).filter(|p| p.len() > 3 && p[2] == b' ').count())
        .unwrap_or(0);
    let git_dir = git::git(path, &["rev-parse", "--absolute-git-dir"]).map(|s| PathBuf::from(s.trim())).ok();
    let state = git_dir.and_then(|g| {
        if g.join("MERGE_HEAD").exists() {
            Some("merging")
        } else if g.join("rebase-merge").exists() || g.join("rebase-apply").exists() {
            Some("rebasing")
        } else if g.join("CHERRY_PICK_HEAD").exists() {
            Some("cherry-picking")
        } else if g.join("REVERT_HEAD").exists() {
            Some("reverting")
        } else {
            None
        }
        .map(String::from)
    });
    let last = git::git(path, &["log", "-1", "--format=%s%x1f%at"]).ok();
    let (last_subject, last_time) = match last.as_deref().and_then(|s| s.trim_end().split_once('\u{1f}')) {
        Some((s, t)) => (Some(s.to_string()), t.parse().ok()),
        None => (None, None),
    };
    Ok(RepoOverview {
        path: crate::proc::norm(path),
        exists: true,
        branch,
        head,
        upstream,
        ahead,
        behind,
        changes,
        state,
        last_subject,
        last_time,
        remotes: git::git(path, &["remote"]).map(|s| s.lines().map(String::from).collect()).unwrap_or_default(),
        worktrees: git::worktrees(path).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::repo_name_from_url;

    #[test]
    fn names_from_urls() {
        assert_eq!(repo_name_from_url("https://github.com/a/b.git"), "b");
        assert_eq!(repo_name_from_url("git@github.com:a/foo-bar.git"), "foo-bar");
        assert_eq!(repo_name_from_url("https://example.com/x/y/"), "y");
    }
}
