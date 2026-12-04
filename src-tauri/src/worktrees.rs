//! Managing a repository's existing `git worktree`s: list, add, remove, lock,
//! move, prune, repair, and moving a worktree into an Orion workspace.

use crate::bail;
use crate::error::Result;
use crate::git::{self, WorktreeInfo};
use crate::store::{Repo, Scope, Store, Workspace, WorkspaceItem};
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
    /// Id of the imported repo this worktree belongs to, if the repo is imported.
    pub repo_id: Option<String>,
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

pub(crate) fn same_path(a: &str, b: &str) -> bool {
    crate::proc::norm(a) == crate::proc::norm(b) || path_key(a) == path_key(b)
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub message: String,
    /// New location of the worktree the action was about (move / adopt).
    pub path: Option<String>,
}

fn done(message: impl Into<String>) -> Result<ActionResult> {
    Ok(ActionResult { message: message.into(), path: None })
}

/// The repository that `path` (any of its worktrees) belongs to.
struct Ctx {
    /// Where to run management commands: the main worktree, so the
    /// worktree being acted on is never the current directory.
    root: PathBuf,
    /// The imported repo record, if this repository was imported.
    repo: Option<Repo>,
    entries: Vec<WorktreeEntry>,
}

impl Ctx {
    fn load(store: &Store, path: &str) -> Result<Ctx> {
        let p = Path::new(path);
        if !p.exists() {
            bail!("目录不存在: {path}");
        }
        let infos = git::worktrees(p)?;
        let (repos, workspaces) = store.read(|d| (d.repos.clone(), d.workspaces.clone()));
        let repo = repos.into_iter().find(|r| infos.iter().any(|i| same_path(&i.path, &r.path)));
        let root = infos.first().map(|m| PathBuf::from(&m.path)).filter(|m| m.exists()).unwrap_or_else(|| p.to_path_buf());
        let entries = infos
            .into_iter()
            .map(|info| WorktreeEntry {
                short_head: info.head.as_ref().map(|h| h.chars().take(8).collect()),
                exists: Path::new(&info.path).exists(),
                is_repo_root: repo.as_ref().is_some_and(|r| same_path(&info.path, &r.path)),
                workspace: workspace_of(&workspaces, &info.path).map(|(w, _)| WorkspaceRef { id: w.id, name: w.name }),
                repo_id: repo.as_ref().map(|r| r.id.clone()),
                info,
            })
            .collect();
        Ok(Ctx { root, repo, entries })
    }

    fn entry(&self, path: &str) -> Result<WorktreeEntry> {
        Ok(self.entries.iter().find(|e| same_path(&e.info.path, path)).cloned().ok_or("工作树不存在")?)
    }

    fn label(&self) -> String {
        self.repo.as_ref().map(|r| r.name.clone()).unwrap_or_else(|| {
            Path::new(&self.root).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        })
    }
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

/// All worktrees of the repository containing `path`.
pub fn list(store: &Store, path: &str) -> Result<Vec<WorktreeEntry>> {
    Ok(Ctx::load(store, path)?.entries)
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
pub fn add(store: &Store, path: &str, input: AddWorktree) -> Result<String> {
    let c = Ctx::load(store, path)?;
    let target = check_target(&input.path)?;
    git_add(&c.root, &c.label(), &target, &input.branch, input.create_branch, input.base.as_deref())?;
    Ok(crate::proc::norm(&target))
}

/// Point the sessions of the worktree at `from` to its new location `to`.
pub(crate) fn retarget_sessions(store: &Store, from: &str, to: &str) -> Result<()> {
    store.write(|d| {
        for s in &mut d.sessions {
            if matches!(&s.scope, Scope::Worktree(p) if same_path(p, from)) {
                s.scope = Scope::Worktree(to.to_string());
                s.cwd = to.to_string();
            }
        }
        Ok(())
    })
}

/// Run `action` on the repository containing `repo_path` (any of its worktrees).
pub fn run(store: &Store, repo_path: &str, action: WorktreeAction) -> Result<ActionResult> {
    let c = Ctx::load(store, repo_path)?;
    let rp = c.root.clone();
    match action {
        WorktreeAction::Remove { path, force, delete_branch } => {
            let e = c.entry(&path)?;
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
            store.drop_sessions(|s| matches!(s, Scope::Worktree(p) if same_path(p, &e.info.path)))?;
            let mut msg = "工作树已删除".to_string();
            if let (true, Some(b)) = (delete_branch, &e.info.branch) {
                match git::git(&rp, &["branch", if force { "-D" } else { "-d" }, b]) {
                    Ok(_) => msg = format!("工作树与分支 {b} 已删除"),
                    Err(err) => msg = format!("工作树已删除，但分支 {b} 未删除：{err}"),
                }
            }
            done(msg)
        }
        WorktreeAction::Lock { path, reason } => {
            let e = c.entry(&path)?;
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
            done("已锁定")
        }
        WorktreeAction::Unlock { path } => {
            let e = c.entry(&path)?;
            git::git(&rp, &["worktree", "unlock", &e.info.path])?;
            done("已解锁")
        }
        WorktreeAction::Move { path, new_path } => {
            let e = c.entry(&path)?;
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
            let to = crate::proc::norm(&target);
            retarget_sessions(store, &e.info.path, &to)?;
            Ok(ActionResult { message: format!("已移动到 {to}"), path: Some(to) })
        }
        WorktreeAction::Prune => {
            let before = git::worktrees(&rp)?.len();
            git::git(&rp, &["worktree", "prune"])?;
            let removed = before.saturating_sub(git::worktrees(&rp)?.len());
            done(if removed == 0 { "没有需要清理的工作树".into() } else { format!("已清理 {removed} 个失效工作树") })
        }
        WorktreeAction::Repair => {
            git::git(&rp, &["worktree", "repair"])?;
            done("工作树链接已修复")
        }
        WorktreeAction::AdoptToWorkspace { path, workspace_id } => {
            let ws = store.read(|d| d.workspaces.iter().find(|w| w.id == workspace_id).cloned()).ok_or("工作区不存在")?;
            let taken: Vec<String> = ws.items.iter().map(|i| i.name.clone()).collect();
            let item = adopt_into(store, Path::new(&ws.path), &taken, &path, None)?;
            let to = item.path.clone();
            workspace::push_item(store, &ws.id, item)?;
            Ok(ActionResult { message: format!("已移入工作区「{}」", ws.name), path: Some(to) })
        }
    }
}

/// Move an existing linked worktree into the workspace folder `ws_path` and
/// return it as a workspace item (not yet recorded in any workspace). Its
/// sessions follow it. With `repo_id`, the worktree must belong to that repo.
pub(crate) fn adopt_into(store: &Store, ws_path: &Path, taken: &[String], path: &str, repo_id: Option<&str>) -> Result<WorkspaceItem> {
    let c = Ctx::load(store, path)?;
    let e = c.entry(path)?;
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
    let repo = c.repo.clone().ok_or("该仓库尚未导入 Orion Code，无法移入工作区")?;
    if repo_id.is_some_and(|id| id != repo.id) {
        bail!("工作树不属于所选仓库");
    }
    std::fs::create_dir_all(ws_path)?;
    let folder = workspace::unique_folder(ws_path, taken, &repo.name);
    let dest = ws_path.join(&folder);
    git::git(&c.root, &["worktree", "move", &e.info.path, &dest.to_string_lossy()])?;
    let branch = git::current_branch(&dest).or(e.short_head.clone()).unwrap_or_else(|| "HEAD".into());
    let to = crate::proc::norm(&dest);
    retarget_sessions(store, &e.info.path, &to)?;
    Ok(WorkspaceItem { repo_id: repo.id, name: folder, path: to, branch, base: None, created_branch: false })
}

/// Undo `adopt_into`: move the worktree at `path` back to `original`.
pub(crate) fn move_back(store: &Store, path: &str, original: &str) -> Result<()> {
    let c = Ctx::load(store, path)?;
    git::git(&c.root, &["worktree", "move", path, original])?;
    retarget_sessions(store, path, original)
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
        let repo = Repo { id: new_id(), name: "app".into(), path: crate::proc::norm(&repo_dir), origin_url: None, added_at: now_ms(), run_configs: vec![] };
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
        let added = add(&store, &repo.path, AddWorktree { path: p(&wt), branch: "feat".into(), create_branch: true, base: Some("main".into()) }).unwrap();
        let l = list(&store, &repo.path).unwrap();
        assert_eq!(l.len(), 2);
        assert!(l[0].info.is_main && l[0].is_repo_root);
        let e = l.iter().find(|e| same_path(&e.info.path, &added)).unwrap();
        assert_eq!(e.info.branch.as_deref(), Some("feat"));
        assert!(e.exists && e.workspace.is_none());
        assert_eq!(e.repo_id.as_deref(), Some(repo.id.as_str()));

        // the main worktree is protected
        assert!(run(&store, &repo.path, WorktreeAction::Remove { path: repo.path.clone(), force: true, delete_branch: false }).is_err());

        // lock / locked removal refused / unlock
        run(&store, &repo.path, WorktreeAction::Lock { path: added.clone(), reason: Some("wip".into()) }).unwrap();
        let e = Ctx::load(&store, &repo.path).unwrap().entry(&added).unwrap();
        assert!(e.info.locked && e.info.lock_reason.as_deref() == Some("wip"));
        assert!(run(&store, &repo.path, WorktreeAction::Remove { path: added.clone(), force: false, delete_branch: false }).is_err());
        run(&store, &repo.path, WorktreeAction::Unlock { path: added.clone() }).unwrap();

        // move
        let moved = root.join("elsewhere").join("feat");
        let r = run(&store, &repo.path, WorktreeAction::Move { path: added.clone(), new_path: p(&moved) }).unwrap();
        assert_eq!(r.path.as_deref(), Some(p(&moved).as_str()));
        // commands also work when invoked from a linked worktree
        assert_eq!(list(&store, &p(&moved)).unwrap().len(), 2);
        assert!(moved.join(".git").exists() && !wt.exists());

        // adopt into a workspace, which moves it into the workspace folder
        let ws_dir = root.join("ws");
        let ws = Workspace { id: new_id(), name: "ws".into(), path: p(&ws_dir), created_at: now_ms(), items: vec![] };
        store.write(|d| {
            d.workspaces.push(ws.clone());
            Ok(())
        })
        .unwrap();
        run(&store, &repo.path, WorktreeAction::AdoptToWorkspace { path: p(&moved), workspace_id: ws.id.clone() }).unwrap();
        let item = store.read(|d| d.workspaces[0].items[0].clone());
        assert_eq!(item.name, "app");
        assert_eq!(item.branch, "feat");
        assert!(!item.created_branch);
        assert!(ws_dir.join("app").join(".git").exists());
        assert!(ws_dir.join("AGENTS.md").exists());
        let e = Ctx::load(&store, &repo.path).unwrap().entry(&item.path).unwrap();
        assert_eq!(e.workspace.as_ref().map(|w| w.id.as_str()), Some(ws.id.as_str()));
        // workspace members can't be moved from the repo view
        assert!(run(&store, &repo.path, WorktreeAction::Move { path: item.path.clone(), new_path: p(&root.join("x")) }).is_err());

        // remove with branch deletion also drops the workspace item
        let msg = run(&store, &repo.path, WorktreeAction::Remove { path: item.path.clone(), force: false, delete_branch: true }).unwrap();
        assert!(msg.message.contains("feat"), "{}", msg.message);
        assert!(store.read(|d| d.workspaces[0].items.is_empty()));
        assert!(!git::git_ok(Path::new(&repo.path), &["show-ref", "--verify", "--quiet", "refs/heads/feat"]));
        assert_eq!(list(&store, &repo.path).unwrap().len(), 1);

        // prune a worktree whose directory was deleted by hand
        let gone = root.join("gone");
        add(&store, &repo.path, AddWorktree { path: p(&gone), branch: "main".into(), create_branch: false, base: None }).unwrap_err(); // main is checked out
        add(&store, &repo.path, AddWorktree { path: p(&gone), branch: "tmp".into(), create_branch: true, base: None }).unwrap();
        std::fs::remove_dir_all(&gone).unwrap();
        let l = list(&store, &repo.path).unwrap();
        assert!(l.iter().any(|e| !e.exists && e.info.prunable));
        assert_eq!(run(&store, &repo.path, WorktreeAction::Prune).unwrap().message, "已清理 1 个失效工作树");
        assert_eq!(list(&store, &repo.path).unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    fn worktree_session(store: &Store, path: &str) -> String {
        crate::agent::create(
            store,
            crate::agent::CreateSession { scope: Scope::Worktree(path.into()), agent: "claude".into(), title: None, model: None, effort: None, fast: None, access: None },
        )
        .unwrap()
        .id
    }

    #[test]
    fn worktree_sessions_follow_moves_and_removal() {
        let (root, store, repo) = setup();
        let wt = add(&store, &repo.path, AddWorktree { path: p(&root.join("app-wt")), branch: "wt".into(), create_branch: true, base: None }).unwrap();
        // a trailing slash is normalised away
        let sid = worktree_session(&store, &format!("{wt}/"));
        let scope_of = |id: &str| store.read(|d| d.sessions.iter().find(|s| s.id == id).map(|s| (s.scope.clone(), s.cwd.clone())));
        assert_eq!(scope_of(&sid), Some((Scope::Worktree(wt.clone()), wt.clone())));

        // moving the worktree carries its sessions along
        let moved = p(&root.join("moved"));
        run(&store, &repo.path, WorktreeAction::Move { path: wt.clone(), new_path: moved.clone() }).unwrap();
        assert_eq!(scope_of(&sid), Some((Scope::Worktree(moved.clone()), moved.clone())));

        // removing it deletes them
        run(&store, &repo.path, WorktreeAction::Remove { path: moved.clone(), force: true, delete_branch: false }).unwrap();
        assert_eq!(scope_of(&sid), None);

        // a missing directory can't host a new session
        assert!(crate::agent::create(
            &store,
            crate::agent::CreateSession { scope: Scope::Worktree(moved), agent: "claude".into(), title: None, model: None, effort: None, fast: None, access: None },
        )
        .is_err());

        // removing the repo drops the sessions of its remaining worktrees
        let wt2 = add(&store, &repo.path, AddWorktree { path: p(&root.join("app-wt2")), branch: "wt2".into(), create_branch: true, base: None }).unwrap();
        let sid2 = worktree_session(&store, &wt2);
        crate::repos::remove(&store, &repo.id).unwrap();
        assert_eq!(scope_of(&sid2), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_creation_adopts_existing_worktrees() {
        use crate::workspace::{create, CreateWorkspace, ItemSpec};
        let (root, store, repo) = setup();
        let wt = add(&store, &repo.path, AddWorktree { path: p(&root.join("app-wt")), branch: "wt".into(), create_branch: true, base: None }).unwrap();
        let sid = worktree_session(&store, &wt);
        let existing = |path: &str, repo_id: &str| ItemSpec { repo_id: repo_id.into(), branch: String::new(), create_branch: false, base: None, existing: Some(path.into()) };

        // a failure later in the list moves the adopted worktree back
        let bad = CreateWorkspace { name: "ws1".into(), parent_dir: Some(p(&root)), items: vec![existing(&wt, &repo.id), existing("/nowhere", "missing-repo")] };
        assert!(create(&store, bad).is_err());
        assert!(Path::new(&wt).join(".git").exists());
        assert!(!root.join("ws1").exists());
        let scope_of = |id: &str| store.read(|d| d.sessions.iter().find(|s| s.id == id).map(|s| s.scope.clone()));
        assert_eq!(scope_of(&sid), Some(Scope::Worktree(wt.clone())));

        // the wrong repo is refused
        let wrong = CreateWorkspace { name: "ws2".into(), parent_dir: Some(p(&root)), items: vec![existing(&wt, "other")] };
        assert!(create(&store, wrong).is_err());

        let ws = create(&store, CreateWorkspace { name: "ws3".into(), parent_dir: Some(p(&root)), items: vec![existing(&wt, &repo.id)] }).unwrap();
        let item = &ws.items[0];
        assert_eq!(item.branch, "wt");
        assert!(!item.created_branch);
        assert!(!Path::new(&wt).exists() && Path::new(&item.path).join(".git").exists());
        assert_eq!(scope_of(&sid), Some(Scope::Worktree(item.path.clone())));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_non_empty_or_relative_targets() {
        let (root, store, repo) = setup();
        let spec = |path: String| AddWorktree { path, branch: "x".into(), create_branch: true, base: None };
        assert!(add(&store, &repo.path, spec("relative/dir".into())).is_err());
        assert!(add(&store, &repo.path, spec(repo.path.clone())).is_err());
        // an empty existing dir is fine
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        add(&store, &repo.path, spec(p(&empty))).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
