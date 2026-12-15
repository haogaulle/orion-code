//! Workspaces: a named set of repositories and git worktrees, each left where it
//! is on disk. The workspace only refers to them; its own folder holds files
//! that describe the set to editors and agents (and is where its AI sessions run,
//! with every member passed to the agent as an extra directory).

use crate::bail;
use crate::error::Result;
use crate::git;
use crate::store::{now_ms, new_id, Repo, Store, Workspace, WorkspaceItem};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ItemSpec {
    pub repo_id: String,
    /// Branch to check out in a new worktree.
    pub branch: String,
    /// Create `branch` from `base` (otherwise check out the existing branch).
    pub create_branch: bool,
    pub base: Option<String>,
    /// Use this existing working tree of the repository in place instead: one
    /// of its linked worktrees, or the repository folder itself.
    #[serde(default)]
    pub existing: Option<String>,
    /// Where to create the new worktree; empty picks `<repo>.worktrees/<branch>`
    /// next to the repository.
    #[serde(default)]
    pub path: Option<String>,
    /// Optional working directories relative to the new worktree root.
    /// Ignored when `existing` is set (the existing worktree's working directories are inherited).
    #[serde(default)]
    pub work_dirs: Vec<String>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CreateWorkspace {
    pub name: String,
    pub items: Vec<ItemSpec>,
}

pub(crate) fn slug(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "workspace".into() } else { s }
}

/// Candidate top-level names for a workspace member. When a worktree targets a
/// single subdirectory of a monorepo, include its leaf folder name so multiple
/// subprojects from the same repo are immediately distinguishable; when it
/// combines 2+ subdirectories, keep the concise repo/branch base because each
/// subdirectory gets its own `<member>-<dir>` mount folder.
fn member_name_bases(repo_name: &str, branch: &str, work_dirs: &[String], is_repo: bool) -> Vec<String> {
    if let [rel] = work_dirs {
        if !rel.is_empty() {
            let leaf = slug(rel.rsplit('/').next().unwrap_or(rel));
            return vec![
                format!("{repo_name}-{leaf}"),
                format!("{repo_name}-{leaf}-{}", slug(&branch.replace('/', "-"))),
            ];
        }
    }
    let mut bases = vec![repo_name.to_string()];
    if !is_repo {
        bases.push(format!("{repo_name}-{}", slug(&branch.replace('/', "-"))));
    }
    bases
}

/// A member name not yet used in the workspace (compared case-insensitively,
/// since names are folder names in the file tree).
fn unique_name(taken: &[String], bases: &[String]) -> String {
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if let Some(b) = bases.iter().find(|b| free(b)) {
        return b.clone();
    }
    let base = &bases[0];
    (2..).map(|n| format!("{base}-{n}")).find(|n| free(n)).unwrap()
}

pub(crate) fn member_name(repo_name: &str, branch: &str, work_dirs: &[String], is_repo: bool, taken: &[String]) -> String {
    let bases = member_name_bases(repo_name, branch, work_dirs, is_repo);
    unique_name(taken, &bases)
}

#[derive(Debug, Clone)]
pub struct WorkspaceMount {
    /// Unique top-level folder name in the workspace file tree, `.code-workspace`, and `AGENTS.md`.
    pub name: String,
    /// Effective working directory path on disk.
    pub path: String,
    /// Underlying git worktree/repository root path.
    pub git_path: String,
    pub branch: String,
    /// Configured relative working directory inside `git_path`, if narrowed.
    pub work_dir: Option<String>,
    /// Parent `WorkspaceItem.name`.
    pub item_name: String,
}

/// Expand every member of `ws` into its effective mounted working directories.
/// Members with 0 or 1 configured `work_dir` yield 1 mount (`item.name`); members with
/// 2+ configured `work_dirs` expand to one mount per directory (`<item.name>-<label>`).
pub fn mount_entries(ws: &Workspace) -> Vec<WorkspaceMount> {
    let mut used: Vec<String> = Vec::new();
    let mut alloc = |base: &str| -> String {
        let name = if !used.iter().any(|u| u.to_lowercase() == base.to_lowercase()) {
            base.to_string()
        } else {
            (2..)
                .map(|n| format!("{base}-{n}"))
                .find(|cand| !used.iter().any(|u| u.to_lowercase() == cand.to_lowercase()))
                .unwrap()
        };
        used.push(name.clone());
        name
    };
    let mut out = Vec::new();
    for i in &ws.items {
        match i.work_dirs.as_slice() {
            [] => {
                let name = alloc(&i.name);
                out.push(WorkspaceMount {
                    name,
                    path: crate::proc::norm(&i.path),
                    git_path: i.path.clone(),
                    branch: i.branch.clone(),
                    work_dir: None,
                    item_name: i.name.clone(),
                });
            }
            [only] => {
                let name = alloc(&i.name);
                out.push(WorkspaceMount {
                    name,
                    path: crate::worktrees::join_work_dir(&i.path, Some(only)),
                    git_path: i.path.clone(),
                    branch: i.branch.clone(),
                    work_dir: Some(only.clone()),
                    item_name: i.name.clone(),
                });
            }
            many => {
                let labels = crate::worktrees::dir_labels(many);
                for (rel, lbl) in many.iter().zip(labels) {
                    let cand = format!("{}-{lbl}", i.name);
                    let name = alloc(&cand);
                    out.push(WorkspaceMount {
                        name,
                        path: crate::worktrees::join_work_dir(&i.path, Some(rel)),
                        git_path: i.path.clone(),
                        branch: i.branch.clone(),
                        work_dir: Some(rel.clone()),
                        item_name: i.name.clone(),
                    });
                }
            }
        }
    }
    out
}

/// `<parent>/<repo>.worktrees/<branch>`, made unique if taken.
pub fn default_worktree_path(repo_path: &Path, branch: &str) -> PathBuf {
    let name = repo_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into());
    let root = repo_path.parent().unwrap_or(repo_path).join(format!("{name}.worktrees"));
    let base = slug(&branch.replace('/', "-"));
    let busy = |p: &Path| p.exists() && p.read_dir().map(|mut d| d.next().is_some()).unwrap_or(true);
    let mut p = root.join(&base);
    let mut n = 2;
    while busy(&p) {
        p = root.join(format!("{base}-{n}"));
        n += 1;
    }
    p
}

fn find_repo(store: &Store, id: &str) -> Result<Repo> {
    Ok(store.read(|d| d.repos.iter().find(|r| r.id == id).cloned()).ok_or("仓库不存在")?)
}

/// Make a workspace member from `spec`: an existing working tree of the
/// repository used in place, or a new worktree created where asked.
fn make_item(store: &Store, ws: &[WorkspaceItem], spec: &ItemSpec) -> Result<WorkspaceItem> {
    let repo = find_repo(store, &spec.repo_id)?;
    let repo_path = PathBuf::from(&repo.path);
    let taken: Vec<String> = ws.iter().map(|i| i.name.clone()).collect();
    if let Some(existing) = spec.existing.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        let trees = git::worktrees(&repo_path)?;
        let tree = trees
            .iter()
            .find(|t| crate::worktrees::same_path(&t.path, existing))
            .ok_or_else(|| crate::error::AppError::Msg(format!("{existing} 不是仓库 {} 的工作树", repo.name)))?;
        if !Path::new(&tree.path).is_dir() {
            bail!("工作树目录不存在: {}", tree.path);
        }
        let path = crate::proc::norm(&tree.path);
        if ws.iter().any(|i| crate::worktrees::same_path(&i.path, &path)) {
            bail!("{path} 已在工作区中");
        }
        let branch = git::current_branch(Path::new(&path)).or_else(|| tree.head.as_ref().map(|h| h.chars().take(8).collect())).unwrap_or_else(|| "HEAD".into());
        let is_repo = crate::worktrees::same_path(&path, &repo.path);
        let work_dirs = if is_repo { vec![] } else { store.read(|d| d.worktree_work_dirs(&path)) };
        let name = member_name(&repo.name, &branch, &work_dirs, is_repo, &taken);
        return Ok(WorkspaceItem {
            repo_id: repo.id,
            name,
            path,
            branch,
            base: None,
            created_branch: false,
            created_worktree: false,
            work_dirs,
        });
    }
    let work_dirs = crate::worktrees::resolve_work_dirs_input(&repo.path, &spec.work_dirs)?;
    if !work_dirs.is_empty() {
        let start_ref = if spec.create_branch {
            spec.base.as_deref().map(str::trim).filter(|b| !b.is_empty()).unwrap_or("HEAD")
        } else {
            spec.branch.trim()
        };
        for rel in &work_dirs {
            crate::worktrees::validate_work_dir_in_ref(&repo_path, start_ref, rel)?;
        }
    }
    let target = match spec.path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => crate::worktrees::check_target(p)?,
        None => default_worktree_path(&repo_path, &spec.branch),
    };
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let created_branch = crate::worktrees::git_add(&repo_path, &repo.name, &target, &spec.branch, spec.create_branch, spec.base.as_deref())?;
    let norm_target = crate::proc::norm(&target);
    if !work_dirs.is_empty() {
        for rel in &work_dirs {
            let eff = crate::worktrees::join_work_dir(&norm_target, Some(rel));
            if !Path::new(&eff).is_dir() {
                let _ = git::git(&repo_path, &["worktree", "remove", "--force", &norm_target]);
                if created_branch {
                    let _ = git::git(&repo_path, &["branch", "-D", spec.branch.trim()]);
                }
                bail!("新工作树中不存在工作目录: {rel}");
            }
        }
        store.write(|d| {
            d.set_worktree_work_dirs(&norm_target, work_dirs.clone());
            Ok(())
        })?;
    }
    let branch = git::current_branch(&target).unwrap_or_else(|| spec.branch.trim().to_string());
    let name = member_name(&repo.name, &branch, &work_dirs, false, &taken);
    Ok(WorkspaceItem {
        repo_id: repo.id,
        name,
        path: norm_target,
        branch,
        base: spec.base.clone(),
        created_branch,
        created_worktree: true,
        work_dirs,
    })
}

/// Delete the worktree of a member created for the workspace (and its branch,
/// if we made that too). Other members are left alone.
fn delete_worktree(store: &Store, item: &WorkspaceItem, delete_branch: bool) -> Result<()> {
    if !item.created_worktree {
        return Ok(());
    }
    let repo_path = store.read(|d| d.repos.iter().find(|r| r.id == item.repo_id).map(|r| r.path.clone()));
    let Some(repo_path) = repo_path else { return Ok(()) };
    if crate::worktrees::same_path(&repo_path, &item.path) {
        return Ok(());
    }
    let rp = Path::new(&repo_path);
    if Path::new(&item.path).exists() {
        git::git(rp, &["worktree", "remove", "--force", &item.path])?;
    } else {
        let _ = git::git(rp, &["worktree", "prune"]);
    }
    if delete_branch && item.created_branch {
        let _ = git::git(rp, &["branch", "-D", &item.branch]);
    }
    store.write(|d| {
        d.remove_worktree_work_dirs(&item.path);
        Ok(())
    })?;
    crate::worktrees::remove_code_workspace_file(store, &item.path);
    store.drop_sessions(|s| matches!(s, crate::store::Scope::Worktree(p) if crate::worktrees::same_path(&item.path, p)))?;
    store.prune_extra_scopes(|s| matches!(s, crate::store::Scope::Worktree(p) if crate::worktrees::same_path(&item.path, p)))
}

/// Files in the workspace folder that tell editors and agents where its members are.
pub(crate) fn write_support_files(ws: &Workspace) {
    let dir = Path::new(&ws.path);
    let _ = std::fs::create_dir_all(dir);
    let entries = mount_entries(ws);
    let folders: Vec<serde_json::Value> = entries.iter().map(|m| serde_json::json!({ "name": m.name, "path": m.path })).collect();
    let code_ws = serde_json::json!({ "folders": folders, "settings": {} });
    let _ = std::fs::write(code_workspace_file(ws), serde_json::to_string_pretty(&code_ws).unwrap_or_default());

    let mut md = format!(
        "<!-- generated by Orion Code; edits are overwritten when the workspace changes -->\n# Workspace: {}\n\n\
         This workspace groups the repositories and git worktrees below. They are not inside this folder: \
         each stays where it is on disk, so always use the absolute paths.\n\n\
         | Name | Path | Branch |\n|---|---|---|\n",
        ws.name
    );
    for m in &entries {
        md.push_str(&format!("| {} | `{}` | `{}` |\n", m.name, m.path, m.branch));
    }
    md.push_str(
        "\n- Each path is an independent git working tree (or a designated working directory inside one) with its own branch. Run git, build and test commands \
         inside the path they concern (for example `git -C <path> status`).\n\
         - Searching from this folder finds nothing: give search tools (Grep, Glob, rg, find) one of the paths above \
         explicitly, and search each path that may be relevant.\n\
         - A path may have its own CLAUDE.md / AGENTS.md with instructions for that project: read it before working there.\n\
         - Put new files inside the path they belong to, never in this folder.\n",
    );
    for f in ["AGENTS.md", "CLAUDE.md"] {
        let _ = std::fs::write(dir.join(f), &md);
    }
}

pub fn create(store: &Store, input: CreateWorkspace) -> Result<Workspace> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        bail!("请输入工作区名称");
    }
    if input.items.is_empty() {
        bail!("请至少选择一个仓库或工作树");
    }
    let mut items: Vec<WorkspaceItem> = Vec::new();
    for spec in &input.items {
        match make_item(store, &items, spec) {
            Ok(item) => items.push(item),
            Err(e) => {
                // Undo: delete the worktrees made so far; ones used in place stay as they were.
                for it in &items {
                    let _ = delete_worktree(store, it, true);
                }
                return Err(e);
            }
        }
    }
    let id = new_id();
    let ws_path = store.workspace_dir(&id);
    let ws = Workspace { id, name, path: crate::proc::norm(&ws_path), created_at: now_ms(), items };
    std::fs::create_dir_all(&ws_path)?;
    write_support_files(&ws);
    store.write(|d| {
        d.workspaces.push(ws.clone());
        Ok(())
    })?;
    Ok(ws)
}

fn find(store: &Store, ws_id: &str) -> Result<Workspace> {
    Ok(store.read(|d| d.workspaces.iter().find(|w| w.id == ws_id).cloned()).ok_or("工作区不存在")?)
}

pub fn add_item(store: &Store, ws_id: &str, spec: ItemSpec) -> Result<Workspace> {
    let ws = find(store, ws_id)?;
    let item = make_item(store, &ws.items, &spec)?;
    push_item(store, ws_id, item)
}

/// Take a member out of the workspace. Its worktree is deleted only when it
/// was created for the workspace and `delete_worktree` is set.
pub fn remove_item(store: &Store, ws_id: &str, item_path: &str, delete_worktree: bool, delete_branch: bool) -> Result<Workspace> {
    let ws = find(store, ws_id)?;
    let item = ws.items.iter().find(|i| i.path == item_path).cloned().ok_or("工作区中没有这个成员")?;
    if delete_worktree {
        self::delete_worktree(store, &item, delete_branch)?;
    }
    forget_item(store, ws_id, item_path)
}

/// Drop an item from the workspace record (the worktree itself is untouched).
pub(crate) fn forget_item(store: &Store, ws_id: &str, item_path: &str) -> Result<Workspace> {
    let ws = store.write(|d| {
        let w = d.workspaces.iter_mut().find(|w| w.id == ws_id).ok_or("工作区不存在")?;
        w.items.retain(|i| i.path != item_path);
        Ok(w.clone())
    })?;
    write_support_files(&ws);
    Ok(ws)
}

/// Record a member made elsewhere.
pub(crate) fn push_item(store: &Store, ws_id: &str, item: WorkspaceItem) -> Result<Workspace> {
    let ws = store.write(|d| {
        let w = d.workspaces.iter_mut().find(|w| w.id == ws_id).ok_or("工作区不存在")?;
        w.items.push(item);
        Ok(w.clone())
    })?;
    write_support_files(&ws);
    Ok(ws)
}

/// Add an existing working tree (a linked worktree, or the repository folder)
/// of an imported repository to a workspace, in place.
pub fn add_existing(store: &Store, ws_id: &str, repo_id: &str, path: &str) -> Result<Workspace> {
    let spec = ItemSpec { repo_id: repo_id.into(), branch: String::new(), create_branch: false, base: None, existing: Some(path.into()), path: None, work_dirs: vec![] };
    add_item(store, ws_id, spec)
}

/// A worktree moved from `from` to `to`: members referring to it follow.
pub(crate) fn member_moved(store: &Store, from: &str, to: &str) -> Result<()> {
    let changed = store.write(|d| {
        let mut changed = Vec::new();
        for w in &mut d.workspaces {
            let mut hit = false;
            for i in &mut w.items {
                if crate::worktrees::same_path(&i.path, from) {
                    i.path = to.to_string();
                    hit = true;
                }
            }
            if hit {
                changed.push(w.clone());
            }
        }
        Ok(changed)
    })?;
    changed.iter().for_each(write_support_files);
    Ok(())
}

/// A worktree was deleted: drop it from every workspace.
pub(crate) fn member_gone(store: &Store, path: &str) -> Result<()> {
    let changed = store.write(|d| {
        let mut changed = Vec::new();
        for w in &mut d.workspaces {
            let n = w.items.len();
            w.items.retain(|i| !crate::worktrees::same_path(&i.path, path));
            if w.items.len() != n {
                changed.push(w.clone());
            }
        }
        Ok(changed)
    })?;
    changed.iter().for_each(write_support_files);
    Ok(())
}

pub fn rename(store: &Store, ws_id: &str, name: &str) -> Result<Workspace> {
    let old = find(store, ws_id)?;
    let name = name.trim();
    if name.is_empty() || name == old.name {
        return Ok(old);
    }
    let ws = store.write(|d| {
        let w = d.workspaces.iter_mut().find(|w| w.id == ws_id).ok_or("工作区不存在")?;
        w.name = name.to_string();
        Ok(w.clone())
    })?;
    let _ = std::fs::remove_file(code_workspace_file(&old));
    write_support_files(&ws);
    Ok(ws)
}

/// Delete the workspace. Members stay where they are, except worktrees
/// created for it when `delete_worktrees` is set (with the branches made for them).
pub fn delete(store: &Store, ws_id: &str, delete_worktrees: bool) -> Result<()> {
    let ws = find(store, ws_id)?;
    if delete_worktrees {
        let mut errors = Vec::new();
        for item in &ws.items {
            // Other workspaces may still use it.
            let shared = store.read(|d| d.workspaces.iter().any(|w| w.id != ws.id && w.items.iter().any(|i| crate::worktrees::same_path(&i.path, &item.path))));
            if shared {
                continue;
            }
            if let Err(e) = delete_worktree(store, item, true) {
                errors.push(format!("{}: {e}", item.name));
            }
        }
        if !errors.is_empty() {
            bail!("部分工作树删除失败:\n{}", errors.join("\n"));
        }
    }
    let _ = std::fs::remove_dir_all(store.workspace_dir(&ws.id));
    store.write(|d| {
        d.workspaces.retain(|w| w.id != ws_id);
        Ok(())
    })?;
    let ws_id = ws_id.to_string();
    store.drop_sessions(|s| *s == crate::store::Scope::Workspace(ws_id.clone()))?;
    store.prune_extra_scopes(|s| *s == crate::store::Scope::Workspace(ws_id.clone()))
}

/// Refresh the recorded branch of each member (it may have been switched).
pub fn refresh(store: &Store) -> Result<()> {
    let updates: Vec<(String, String, String)> = store.read(|d| {
        d.workspaces
            .iter()
            .flat_map(|w| w.items.iter().map(move |i| (w.id.clone(), i.path.clone(), i.branch.clone())))
            .collect()
    });
    let mut changed = Vec::new();
    for (wid, path, branch) in updates {
        if let Some(cur) = git::current_branch(Path::new(&path)) {
            if cur != branch {
                changed.push((wid, path, cur));
            }
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let touched = store.write(|d| {
        let mut touched: Vec<Workspace> = Vec::new();
        for (wid, path, cur) in &changed {
            if let Some(w) = d.workspaces.iter_mut().find(|w| &w.id == wid) {
                if let Some(i) = w.items.iter_mut().find(|i| &i.path == path) {
                    i.branch = cur.clone();
                }
                touched.retain(|t| t.id != w.id);
                touched.push(w.clone());
            }
        }
        Ok(touched)
    })?;
    touched.iter().for_each(write_support_files);
    Ok(())
}

/// Path to open in an editor: the .code-workspace file for multi-root VS Code.
pub fn code_workspace_file(ws: &Workspace) -> PathBuf {
    Path::new(&ws.path).join(format!("{}.code-workspace", slug(&ws.name)))
}

/// Prefix of the root the front end uses for a workspace's file tree: its
/// top-level folders are the members, by name.
pub const VIRTUAL_ROOT: &str = "orion-ws:";

/// (name, effective working directory) of each mounted working directory in the workspace
/// that `root` (`orion-ws:<id>`) names.
pub fn mounts(store: &Store, root: &str) -> Option<Vec<(String, String)>> {
    let id = root.strip_prefix(VIRTUAL_ROOT)?;
    Some(store.read(|d| {
        d.workspaces
            .iter()
            .find(|w| w.id == id)
            .map(|w| mount_entries(w).into_iter().map(|m| (m.name, m.path)).collect())
            .unwrap_or_default()
    }))
}
