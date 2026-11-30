//! Managing a repository's existing `git worktree`s: list, add, remove, lock,
//! move, prune, repair, and moving a worktree into an Orion workspace.

use crate::bail;
use crate::error::Result;
use crate::git::{self, WorktreeInfo};
use crate::store::{Repo, Store, Workspace, WorkspaceItem};
use crate::workspace;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRef {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeEntry {
    #[serde(flatten)]
    pub info: WorktreeInfo,
    pub short_head: Option<String>,
    pub exists: bool,
    /// This is the directory the repo was imported from (managed elsewhere in the app).
    pub is_repo_root: bool,
    /// The Orion workspace this worktree belongs to, if any.
    pub workspace: Option<WorkspaceRef>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AddWorktree {
    pub path: String,
    pub branch: String,
    pub create_branch: bool,
    pub base: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum WorktreeAction {
    Remove { path: String, force: bool, delete_branch: bool },
    Lock { path: String, reason: Option<String> },
    Unlock { path: String },
    Move { path: String, new_path: String },
    Prune,
    Repair,
    /// Move the worktree into a workspace folder and register it there.
    AdoptToWorkspace { path: String, workspace_id: String },
}

/// Comparable form of a path (resolves symlinks such as macOS `/var` → `/private/var`).
fn path_key(p: &str) -> String {
    let n = std::fs::canonicalize(p).map(crate::proc::norm).unwrap_or_else(|_| crate::proc::norm(p));
    if cfg!(windows) { n.to_lowercase() } else { n }
}

fn same_path(a: &str, b: &str) -> bool {
    crate::proc::norm(a) == crate::proc::norm(b) || path_key(a) == path_key(b)
}

fn find_repo(store: &Store, repo_id: &str) -> Result<Repo> {
    Ok(store.read(|d| d.repos.iter().find(|r| r.id == repo_id).cloned()).ok_or("仓库不存在")?)
}

fn workspace_of(workspaces: &[Workspace], path: &str) -> Option<(Workspace, WorkspaceItem)> {
    workspaces
        .iter()
        .find_map(|w| w.items.iter().find(|i| same_path(&i.path, path)).map(|i| (w.clone(), i.clone())))
}

/// Create a worktree at `wt_path`. With `create_branch`, `branch` is created from
/// `base` (default HEAD); otherwise an existing local branch is checked out, or a
/// remote branch (`origin/x`) gets a local tracking branch. Returns whether a
/// branch was created.
pub fn git_add(repo_path: &Path, label: &str, wt_path: &Path, branch: &str, create_branch: bool, base: Option<&str>) -> Result<bool> {
    let branch = branch.trim();
    if branch.is_empty() {
        bail!("{label}: 请指定分支");
    }
    let wt = wt_path.to_string_lossy().into_owned();
    if create_branch {
        if !git::git_ok(repo_path, &["check-ref-format", "--branch", branch]) {
            bail!("{label}: 无效的分支名 {branch}");
        }
        let base = base.map(str::trim).filter(|b| !b.is_empty()).unwrap_or("HEAD");
        git::git(repo_path, &["worktree", "add", "-b", branch, &wt, base])?;
        return Ok(true);
    }
    if git::git_ok(repo_path, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]) {
        git::git(repo_path, &["worktree", "add", &wt, branch])?;
        return Ok(false);
    }
    let remote = git::git_ok(repo_path, &["show-ref", "--verify", "--quiet", &format!("refs/remotes/{branch}")]);
    match branch.split_once('/') {
        Some((_, short)) if remote => {
            git::git(repo_path, &["worktree", "add", "--track", "-b", short, &wt, branch])?;
            Ok(true)
        }
        _ => bail!("{label}: 分支 {branch} 不存在"),
    }
}

pub fn list(store: &Store, repo_id: &str) -> Result<Vec<WorktreeEntry>> {
    let repo = find_repo(store, repo_id)?;
    let workspaces = store.read(|d| d.workspaces.clone());
    let infos = git::worktrees(Path::new(&repo.path))?;
    Ok(infos
        .into_iter()
        .map(|info| {
            let workspace = workspace_of(&workspaces, &info.path).map(|(w, _)| WorkspaceRef { id: w.id, name: w.name });
            WorktreeEntry {
                short_head: info.head.as_ref().map(|h| h.chars().take(8).collect()),
                exists: Path::new(&info.path).exists(),
                is_repo_root: same_path(&info.path, &repo.path),
                workspace,
                info,
            }
        })
        .collect())
}

fn entry(store: &Store, repo_id: &str, path: &str) -> Result<WorktreeEntry> {
    Ok(list(store, repo_id)?.into_iter().find(|e| same_path(&e.info.path, path)).ok_or("工作树不存在")?)
}

fn check_target(path: &str) -> Result<PathBuf> {
    let p = PathBuf::from(path.trim());
    if path.trim().is_empty() {
        bail!("请填写工作树目录");
    }
    if !p.is_absolute() {
        bail!("请填写绝对路径: {}", p.display());
    }
    if p.exists() && p.read_dir().map(|mut d| d.next().is_some()).unwrap_or(true) {
        bail!("目录已存在且非空: {}", p.display());
    }
    Ok(p)
}

/// Add a standalone worktree (not part of any workspace). Returns its path.
pub fn add(store: &Store, repo_id: &str, input: AddWorktree) -> Result<String> {
    let repo = find_repo(store, repo_id)?;
    let target = check_target(&input.path)?;
    git_add(Path::new(&repo.path), &repo.name, &target, &input.branch, input.create_branch, input.base.as_deref())?;
    Ok(crate::proc::norm(&target))
}

pub fn run(store: &Store, repo_id: &str, action: WorktreeAction) -> Result<String> {
    let repo = find_repo(store, repo_id)?;
    let rp = PathBuf::from(&repo.path);
    match action {
        WorktreeAction::Remove { path, force, delete_branch } => {
            let e = entry(store, repo_id, &path)?;
            if e.info.is_main {
                bail!("不能删除主工作树");
            }
            if e.is_repo_root {
                bail!("这是仓库自身所在的目录，请改为在仓库列表中移除");
            }
            if e.info.locked && !force {
                bail!("工作树已锁定{}，请先解锁或勾选强制删除", e.info.lock_reason.as_ref().map(|r| format!("（{r}）")).unwrap_or_default());
            }
            if e.exists {
                let mut args = vec!["worktree", "remove"];
                if force {
                    args.push("--force");
                    if e.info.locked {
                        args.push("--force");
                    }
                }
                args.push(&e.info.path);
                git::git(&rp, &args)?;
            } else {
                // Directory already gone: unlock (prune skips locked entries) and prune.
                if e.info.locked {
                    let _ = git::git(&rp, &["worktree", "unlock", &e.info.path]);
                }
                git::git(&rp, &["worktree", "prune"])?;
            }
            if let Some(ws) = &e.workspace {
                let item_path = store.read(|d| workspace_of(&d.workspaces, &e.info.path).map(|(_, i)| i.path));
                if let Some(ip) = item_path {
                    workspace::forget_item(store, &ws.id, &ip)?;
                }
            }
            let mut msg = "工作树已删除".to_string();
            if let (true, Some(b)) = (delete_branch, &e.info.branch) {
                match git::git(&rp, &["branch", if force { "-D" } else { "-d" }, b]) {
                    Ok(_) => msg = format!("工作树与分支 {b} 已删除"),
                    Err(err) => msg = format!("工作树已删除，但分支 {b} 未删除：{err}"),
                }
            }
            Ok(msg)
        }
        WorktreeAction::Lock { path, reason } => {
            let e = entry(store, repo_id, &path)?;
            if e.info.is_main {
                bail!("主工作树无需锁定");
            }
            let mut args = vec!["worktree", "lock"];
            let reason = reason.map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
            if let Some(r) = &reason {
                args.extend(["--reason", r.as_str()]);
            }
            args.push(&e.info.path);
            git::git(&rp, &args)?;
            Ok("已锁定".into())
        }
        WorktreeAction::Unlock { path } => {
            let e = entry(store, repo_id, &path)?;
            git::git(&rp, &["worktree", "unlock", &e.info.path])?;
            Ok("已解锁".into())
        }
        WorktreeAction::Move { path, new_path } => {
            let e = entry(store, repo_id, &path)?;
            if e.info.is_main || e.is_repo_root {
                bail!("不能移动主工作树或仓库自身所在的目录");
            }
            if let Some(ws) = &e.workspace {
                bail!("该工作树属于工作区「{}」，移动会破坏工作区结构", ws.name);
            }
            let target = check_target(&new_path)?;
            if target.exists() {
                // `git worktree move` refuses an existing (even empty) destination.
                std::fs::remove_dir(&target)?;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            git::git(&rp, &["worktree", "move", &e.info.path, &target.to_string_lossy()])?;
            Ok(format!("已移动到 {}", crate::proc::norm(&target)))
        }
        WorktreeAction::Prune => {
            let before = git::worktrees(&rp)?.len();
            git::git(&rp, &["worktree", "prune"])?;
            let removed = before.saturating_sub(git::worktrees(&rp)?.len());
            Ok(if removed == 0 { "没有需要清理的工作树".into() } else { format!("已清理 {removed} 个失效工作树") })
        }
        WorktreeAction::Repair => {
            git::git(&rp, &["worktree", "repair"])?;
            Ok("工作树链接已修复".into())
        }
        WorktreeAction::AdoptToWorkspace { path, workspace_id } => {
            let e = entry(store, repo_id, &path)?;
            if e.info.is_main || e.is_repo_root {
                bail!("不能把主工作树或仓库自身所在的目录移入工作区");
            }
            if let Some(ws) = &e.workspace {
                bail!("该工作树已属于工作区「{}」", ws.name);
            }
            if !e.exists {
                bail!("工作树目录不存在");
            }
            if e.info.locked {
                bail!("工作树已锁定，请先解锁");
            }
            let ws = store.read(|d| d.workspaces.iter().find(|w| w.id == workspace_id).cloned()).ok_or("工作区不存在")?;
            let ws_path = Path::new(&ws.path);
            std::fs::create_dir_all(ws_path)?;
            let taken: Vec<String> = ws.items.iter().map(|i| i.name.clone()).collect();
            let folder = workspace::unique_folder(ws_path, &taken, &repo.name);
            let dest = ws_path.join(&folder);
            git::git(&rp, &["worktree", "move", &e.info.path, &dest.to_string_lossy()])?;
            let branch = git::current_branch(&dest).or(e.short_head.clone()).unwrap_or_else(|| "HEAD".into());
            let item = WorkspaceItem { repo_id: repo.id, name: folder, path: crate::proc::norm(&dest), branch, base: None, created_branch: false };
            workspace::push_item(store, &ws.id, item)?;
            Ok(format!("已移入工作区「{}」", ws.name))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{new_id, now_ms};

    fn sh(dir: &Path, args: &[&str]) {
        git::git(dir, args).unwrap();
    }

    /// A temp dir holding an app store and a repo with one commit.
    fn setup() -> (PathBuf, Store, Repo) {
        let root = std::env::temp_dir().join(format!("orion-wt-{}", new_id()));
        let repo_dir = root.join("app");
        std::fs::create_dir_all(&repo_dir).unwrap();
        sh(&repo_dir, &["init", "-q", "-b", "main"]);
        sh(&repo_dir, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let store = Store::load(root.join("data")).unwrap();
        let repo = Repo { id: new_id(), name: "app".into(), path: crate::proc::norm(&repo_dir), origin_url: None, added_at: now_ms() };
        store.write(|d| {
            d.repos.push(repo.clone());
            Ok(())
        })
        .unwrap();
        (root, store, repo)
    }

    fn p(path: &Path) -> String {
        crate::proc::norm(path)
    }

    #[test]
    fn manages_worktrees_end_to_end() {
        let (root, store, repo) = setup();
        let wt = root.join("app-feat");

        // add with a new branch
        let added = add(&store, &repo.id, AddWorktree { path: p(&wt), branch: "feat".into(), create_branch: true, base: Some("main".into()) }).unwrap();
        let l = list(&store, &repo.id).unwrap();
        assert_eq!(l.len(), 2);
        assert!(l[0].info.is_main && l[0].is_repo_root);
        let e = l.iter().find(|e| same_path(&e.info.path, &added)).unwrap();
        assert_eq!(e.info.branch.as_deref(), Some("feat"));
        assert!(e.exists && e.workspace.is_none());

        // the main worktree is protected
        assert!(run(&store, &repo.id, WorktreeAction::Remove { path: repo.path.clone(), force: true, delete_branch: false }).is_err());

        // lock / locked removal refused / unlock
        run(&store, &repo.id, WorktreeAction::Lock { path: added.clone(), reason: Some("wip".into()) }).unwrap();
        let e = entry(&store, &repo.id, &added).unwrap();
        assert!(e.info.locked && e.info.lock_reason.as_deref() == Some("wip"));
        assert!(run(&store, &repo.id, WorktreeAction::Remove { path: added.clone(), force: false, delete_branch: false }).is_err());
        run(&store, &repo.id, WorktreeAction::Unlock { path: added.clone() }).unwrap();

        // move
        let moved = root.join("elsewhere").join("feat");
        run(&store, &repo.id, WorktreeAction::Move { path: added.clone(), new_path: p(&moved) }).unwrap();
        assert!(moved.join(".git").exists() && !wt.exists());

        // adopt into a workspace, which moves it into the workspace folder
        let ws_dir = root.join("ws");
        let ws = Workspace { id: new_id(), name: "ws".into(), path: p(&ws_dir), created_at: now_ms(), items: vec![] };
        store.write(|d| {
            d.workspaces.push(ws.clone());
            Ok(())
        })
        .unwrap();
        run(&store, &repo.id, WorktreeAction::AdoptToWorkspace { path: p(&moved), workspace_id: ws.id.clone() }).unwrap();
        let item = store.read(|d| d.workspaces[0].items[0].clone());
        assert_eq!(item.name, "app");
        assert_eq!(item.branch, "feat");
        assert!(!item.created_branch);
        assert!(ws_dir.join("app").join(".git").exists());
        assert!(ws_dir.join("AGENTS.md").exists());
        let e = entry(&store, &repo.id, &item.path).unwrap();
        assert_eq!(e.workspace.as_ref().map(|w| w.id.as_str()), Some(ws.id.as_str()));
        // workspace members can't be moved from the repo view
        assert!(run(&store, &repo.id, WorktreeAction::Move { path: item.path.clone(), new_path: p(&root.join("x")) }).is_err());

        // remove with branch deletion also drops the workspace item
        let msg = run(&store, &repo.id, WorktreeAction::Remove { path: item.path.clone(), force: false, delete_branch: true }).unwrap();
        assert!(msg.contains("feat"), "{msg}");
        assert!(store.read(|d| d.workspaces[0].items.is_empty()));
        assert!(!git::git_ok(Path::new(&repo.path), &["show-ref", "--verify", "--quiet", "refs/heads/feat"]));
        assert_eq!(list(&store, &repo.id).unwrap().len(), 1);

        // prune a worktree whose directory was deleted by hand
        let gone = root.join("gone");
        add(&store, &repo.id, AddWorktree { path: p(&gone), branch: "main".into(), create_branch: false, base: None }).unwrap_err(); // main is checked out
        add(&store, &repo.id, AddWorktree { path: p(&gone), branch: "tmp".into(), create_branch: true, base: None }).unwrap();
        std::fs::remove_dir_all(&gone).unwrap();
        let l = list(&store, &repo.id).unwrap();
        assert!(l.iter().any(|e| !e.exists && e.info.prunable));
        assert_eq!(run(&store, &repo.id, WorktreeAction::Prune).unwrap(), "已清理 1 个失效工作树");
        assert_eq!(list(&store, &repo.id).unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_non_empty_or_relative_targets() {
        let (root, store, repo) = setup();
        let spec = |path: String| AddWorktree { path, branch: "x".into(), create_branch: true, base: None };
        assert!(add(&store, &repo.id, spec("relative/dir".into())).is_err());
        assert!(add(&store, &repo.id, spec(repo.path.clone())).is_err());
        // an empty existing dir is fine
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        add(&store, &repo.id, spec(p(&empty))).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
