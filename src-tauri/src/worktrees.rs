//! Managing a repository's existing `git worktree`s: list, add, remove, lock,
//! move, prune, repair, and adding a worktree to Orion workspaces (in place).

use crate::agent::Agents;
use crate::bail;
use crate::error::Result;
use crate::git::{self, WorktreeInfo};
use crate::store::{Repo, Scope, Store, Workspace};
use crate::workspace;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
    /// The Orion workspaces this worktree is a member of.
    pub workspaces: Vec<WorkspaceRef>,
    /// Id of the imported repo this worktree belongs to, if the repo is imported.
    pub repo_id: Option<String>,
    /// Custom working directories relative to this worktree root (empty means root).
    /// Order matters: the first entry is the primary working directory (AI session cwd).
    #[serde(default)]
    pub work_dirs: Vec<String>,
    /// Configured working directories that currently do not exist on disk
    /// (empty when all exist or when the worktree itself does not exist).
    #[serde(default)]
    pub missing_work_dirs: Vec<String>,
    /// Whether every configured working directory (or the worktree root when none are set) currently exists.
    pub work_dir_exists: bool,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AddWorktree {
    pub path: String,
    pub branch: String,
    pub create_branch: bool,
    pub base: Option<String>,
    /// Optional working directories relative to the new worktree root.
    #[serde(default)]
    pub work_dirs: Vec<String>,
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
    /// Add the worktree to a workspace; it stays where it is.
    AddToWorkspace { path: String, workspace_id: String },
    /// Set, modify, reorder, or clear (empty) the custom working directories of a linked worktree.
    SetWorkDirs { path: String, work_dirs: Vec<String> },
}

/// Comparable form of a path (resolves symlinks such as macOS `/var` → `/private/var`).
fn path_key(p: &str) -> String {
    let n = std::fs::canonicalize(p).map(crate::proc::norm).unwrap_or_else(|_| crate::proc::norm(p));
    if cfg!(windows) { n.to_lowercase() } else { n }
}

pub(crate) fn same_path(a: &str, b: &str) -> bool {
    crate::proc::norm(a) == crate::proc::norm(b) || path_key(a) == path_key(b)
}

fn rel_cmp_key(rel: &str) -> String {
    if cfg!(windows) { rel.to_lowercase() } else { rel.to_string() }
}

/// Normalise a relative directory inside a worktree (`""` for the root), or `None`
/// if it is absolute or tries to escape via `..`.
pub fn clean_work_dir(raw: &str) -> Option<String> {
    let c = raw.trim().replace('\\', "/");
    if c.starts_with('/') || c.chars().nth(1) == Some(':') {
        return None;
    }
    let mut parts = Vec::new();
    for p in c.split('/') {
        match p {
            "" | "." => {}
            ".." => return None,
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

/// Clean and deduplicate a list of relative work_dir strings (dropping empty/invalid items),
/// preserving original order.
pub fn dedup_clean_work_dirs(raws: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for raw in raws {
        let Some(c) = clean_work_dir(&raw).filter(|s| !s.is_empty()) else { continue };
        let key = rel_cmp_key(&c);
        if !seen.contains(&key) {
            seen.push(key);
            out.push(c);
        }
    }
    out
}

fn looks_absolute(raw: &str) -> bool {
    let t = raw.trim();
    Path::new(t).is_absolute()
        || t.starts_with('/')
        || t.starts_with('\\')
        || (t.len() >= 2 && t.as_bytes()[0].is_ascii_alphabetic() && t.as_bytes()[1] == b':')
}

fn strip_base_prefix(base: &str, target: &str) -> Option<String> {
    let b_norm = crate::proc::norm(base);
    let t_norm = crate::proc::norm(target);
    let (b_cmp, t_cmp) = if cfg!(windows) { (b_norm.to_lowercase(), t_norm.to_lowercase()) } else { (b_norm.clone(), t_norm.clone()) };
    if t_cmp == b_cmp {
        return Some(String::new());
    }
    let prefix = format!("{}/", b_cmp.trim_end_matches('/'));
    if t_cmp.starts_with(&prefix) {
        return Some(t_norm[prefix.len()..].to_string());
    }
    let b_canon = std::fs::canonicalize(base).ok().map(crate::proc::norm)?;
    let t_canon = std::fs::canonicalize(target).ok().map(crate::proc::norm)?;
    let (bc, tc) = if cfg!(windows) { (b_canon.to_lowercase(), t_canon.to_lowercase()) } else { (b_canon.clone(), t_canon.clone()) };
    if tc == bc {
        return Some(String::new());
    }
    let cprefix = format!("{}/", bc.trim_end_matches('/'));
    if tc.starts_with(&cprefix) {
        return Some(t_canon[cprefix.len()..].to_string());
    }
    None
}

/// Resolve a single user-supplied working directory (relative path, or absolute path inside `base_root`).
/// Returns `Ok(None)` for the root itself, `Ok(Some(rel))` for a subdirectory.
pub fn resolve_work_dir_input(base_root: &str, raw: Option<&str>) -> Result<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if looks_absolute(s) {
        let Some(rel) = strip_base_prefix(base_root, s) else {
            bail!("工作目录必须位于工作树目录内: {}", crate::proc::norm(base_root));
        };
        let cleaned = clean_work_dir(&rel).ok_or("工作目录路径无效")?;
        return Ok((!cleaned.is_empty()).then_some(cleaned));
    }
    let cleaned = clean_work_dir(s).ok_or("工作目录必须是工作树内的相对路径，不能包含 ..")?;
    Ok((!cleaned.is_empty()).then_some(cleaned))
}

/// Resolve and deduplicate a list of user-supplied working directories relative to `base_root`.
/// Empty result means the worktree root itself.
pub fn resolve_work_dirs_input(base_root: &str, raws: &[String]) -> Result<Vec<String>> {
    let mut saw_root = false;
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for raw in raws {
        if raw.trim().is_empty() {
            continue;
        }
        match resolve_work_dir_input(base_root, Some(raw))? {
            None => saw_root = true,
            Some(rel) => {
                let key = rel_cmp_key(&rel);
                if !seen.contains(&key) {
                    seen.push(key);
                    out.push(rel);
                }
            }
        }
    }
    if saw_root && !out.is_empty() {
        bail!("不能同时选择工作树根目录与子目录；如需使用整个工作树，请清空已选子目录");
    }
    Ok(out)
}

/// Join a worktree root with its optional relative working directory.
pub fn join_work_dir(wt_root: &str, work_dir: Option<&str>) -> String {
    match work_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(rel) => crate::proc::norm(Path::new(wt_root).join(rel)),
        None => crate::proc::norm(wt_root),
    }
}

/// Join a worktree root with its list of configured relative working directories
/// (returns `[wt_root]` when `work_dirs` is empty).
#[cfg(test)]
pub fn join_work_dirs(wt_root: &str, work_dirs: &[String]) -> Vec<String> {
    if work_dirs.is_empty() {
        vec![crate::proc::norm(wt_root)]
    } else {
        work_dirs.iter().map(|d| join_work_dir(wt_root, Some(d))).collect()
    }
}

/// Primary effective working directory on disk for `wt_path` according to `store`
/// (the first configured working directory, or `wt_path` itself when none are configured).
pub fn primary_effective_path(store: &Store, wt_path: &str) -> String {
    let wds = store.read(|d| d.worktree_work_dirs(wt_path));
    join_work_dir(wt_path, wds.first().map(String::as_str))
}

/// Compute unique, readable single-segment labels for a list of normalised relative directories.
/// Uses leaf folder names when unambiguous, adding parent segments (`parent-leaf`) on collision,
/// and appending `-2`, `-3`, ... as a final uniqueness guarantee.
pub fn dir_labels(dirs: &[String]) -> Vec<String> {
    let segs: Vec<Vec<&str>> = dirs.iter().map(|d| d.split('/').filter(|s| !s.is_empty()).collect()).collect();
    let mut depth: Vec<usize> = vec![1; segs.len()];
    let make = |i: usize, d: usize| -> String {
        let s = &segs[i];
        let take = d.min(s.len());
        let start = s.len().saturating_sub(take);
        let joined = s[start..].join("-");
        if joined.is_empty() { "dir".into() } else { joined }
    };
    loop {
        let cands: Vec<String> = (0..segs.len()).map(|i| make(i, depth[i]).to_lowercase()).collect();
        let mut grew = false;
        for i in 0..segs.len() {
            if depth[i] < segs[i].len() && cands.iter().enumerate().any(|(j, c)| j != i && c == &cands[i]) {
                depth[i] += 1;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    let mut used: Vec<String> = Vec::with_capacity(segs.len());
    let mut out = Vec::with_capacity(segs.len());
    for i in 0..segs.len() {
        let base = make(i, depth[i]);
        let name = if !used.iter().any(|u| u.to_lowercase() == base.to_lowercase()) {
            base
        } else {
            (2..)
                .map(|n| format!("{base}-{n}"))
                .find(|cand| !used.iter().any(|u| u.to_lowercase() == cand.to_lowercase()))
                .unwrap()
        };
        used.push(name.clone());
        out.push(name);
    }
    out
}

/// Prefix of the virtual root used by the file tree when a worktree combines 2+ working directories.
pub const VIRTUAL_ROOT: &str = "orion-wt:";

/// (label, effective working directory) of each existing configured working directory of the
/// worktree named by `root` (`orion-wt:<wt_path>`).
pub fn mounts(store: &Store, root: &str) -> Option<Vec<(String, String)>> {
    let wt_path = root.strip_prefix(VIRTUAL_ROOT)?;
    let dirs = store.read(|d| d.worktree_work_dirs(wt_path));
    let existing: Vec<String> = dirs
        .into_iter()
        .filter(|rel| Path::new(&join_work_dir(wt_path, Some(rel))).is_dir())
        .collect();
    let labels = dir_labels(&existing);
    Some(
        labels
            .into_iter()
            .zip(existing)
            .map(|(lbl, rel)| (lbl, join_work_dir(wt_path, Some(&rel))))
            .collect(),
    )
}

/// Deterministic filename for a multi-workdir worktree's generated `.code-workspace` file.
fn code_workspace_path(store: &Store, wt_path: &str) -> PathBuf {
    let norm = crate::proc::norm(wt_path);
    let base = Path::new(&norm).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "worktree".into());
    let key = path_key(&norm);
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    store.worktree_workspaces_dir().join(format!("{}-{:016x}.code-workspace", workspace::slug(&base), h))
}

/// If `wt_path` has 2+ existing configured working directories, write (or update) a VS Code
/// `.code-workspace` file listing all of them and return its path.
pub fn write_code_workspace_file(store: &Store, wt_path: &str) -> Option<PathBuf> {
    let dirs = store.read(|d| d.worktree_work_dirs(wt_path));
    let existing: Vec<String> = dirs
        .into_iter()
        .filter(|rel| Path::new(&join_work_dir(wt_path, Some(rel))).is_dir())
        .collect();
    if existing.len() < 2 {
        remove_code_workspace_file(store, wt_path);
        return None;
    }
    let labels = dir_labels(&existing);
    let folders: Vec<serde_json::Value> = labels
        .into_iter()
        .zip(existing)
        .map(|(name, rel)| serde_json::json!({ "name": name, "path": join_work_dir(wt_path, Some(&rel)) }))
        .collect();
    let file = code_workspace_path(store, wt_path);
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = serde_json::json!({ "folders": folders, "settings": {} });
    std::fs::write(&file, serde_json::to_string_pretty(&body).unwrap_or_default()).ok()?;
    Some(file)
}

pub fn remove_code_workspace_file(store: &Store, wt_path: &str) {
    let _ = std::fs::remove_file(code_workspace_path(store, wt_path));
}

/// Check that `rel` is a directory tree in `start_ref` (when `start_ref` resolves in git).
pub(crate) fn validate_work_dir_in_ref(repo_path: &Path, start_ref: &str, rel: &str) -> Result<()> {
    let r = start_ref.trim();
    if r.is_empty() || !git::git_ok(repo_path, &["rev-parse", "--verify", "--quiet", r]) {
        return Ok(());
    }
    let spec = format!("{r}:{rel}");
    match git::git(repo_path, &["cat-file", "-t", &spec]) {
        Ok(kind) if kind.trim() == "tree" => Ok(()),
        _ => bail!("分支或提交 {r} 中不存在工作目录: {rel}"),
    }
}

fn find_work_dirs(dirs: &BTreeMap<String, Vec<String>>, wt_path: &str) -> Vec<String> {
    dirs.iter().find(|(k, _)| same_path(k, wt_path)).map(|(_, v)| v.clone()).unwrap_or_default()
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
        let (repos, workspaces, worktree_dirs) = store.read(|d| (d.repos.clone(), d.workspaces.clone(), d.worktree_dirs.clone()));
        let repo = repos.into_iter().find(|r| infos.iter().any(|i| same_path(&i.path, &r.path)));
        let root = infos.first().map(|m| PathBuf::from(&m.path)).filter(|m| m.exists()).unwrap_or_else(|| p.to_path_buf());
        let entries = infos
            .into_iter()
            .map(|info| {
                let exists = Path::new(&info.path).exists();
                let is_repo_root = repo.as_ref().is_some_and(|r| same_path(&info.path, &r.path));
                let work_dirs = if is_repo_root { vec![] } else { find_work_dirs(&worktree_dirs, &info.path) };
                let missing_work_dirs: Vec<String> = if exists {
                    work_dirs
                        .iter()
                        .filter(|rel| !Path::new(&join_work_dir(&info.path, Some(rel))).is_dir())
                        .cloned()
                        .collect()
                } else {
                    vec![]
                };
                let work_dir_exists = exists && missing_work_dirs.is_empty();
                WorktreeEntry {
                    short_head: info.head.as_ref().map(|h| h.chars().take(8).collect()),
                    exists,
                    is_repo_root,
                    workspaces: workspaces_of(&workspaces, &info.path),
                    repo_id: repo.as_ref().map(|r| r.id.clone()),
                    work_dirs,
                    missing_work_dirs,
                    work_dir_exists,
                    info,
                }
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

fn workspaces_of(workspaces: &[Workspace], path: &str) -> Vec<WorkspaceRef> {
    workspaces
        .iter()
        .filter(|w| w.items.iter().any(|i| same_path(&i.path, path)))
        .map(|w| WorkspaceRef { id: w.id.clone(), name: w.name.clone() })
        .collect()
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

pub(crate) fn check_target(path: &str) -> Result<PathBuf> {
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

/// Add a worktree (it can be added to workspaces later). Returns its path.
pub fn add(store: &Store, path: &str, input: AddWorktree) -> Result<String> {
    let c = Ctx::load(store, path)?;
    let target = check_target(&input.path)?;
    let work_dirs = resolve_work_dirs_input(&crate::proc::norm(&c.root), &input.work_dirs)?;
    if !work_dirs.is_empty() {
        let start_ref = if input.create_branch {
            input.base.as_deref().map(str::trim).filter(|b| !b.is_empty()).unwrap_or("HEAD")
        } else {
            input.branch.trim()
        };
        for rel in &work_dirs {
            validate_work_dir_in_ref(&c.root, start_ref, rel)?;
        }
    }
    git_add(&c.root, &c.label(), &target, &input.branch, input.create_branch, input.base.as_deref())?;
    let norm_target = crate::proc::norm(&target);
    if !work_dirs.is_empty() {
        for rel in &work_dirs {
            let eff = join_work_dir(&norm_target, Some(rel));
            if !Path::new(&eff).is_dir() {
                let _ = git::git(&c.root, &["worktree", "remove", "--force", &norm_target]);
                bail!("新工作树中不存在工作目录: {rel}");
            }
        }
        store.write(|d| {
            d.set_worktree_work_dirs(&norm_target, work_dirs);
            Ok(())
        })?;
    }
    Ok(norm_target)
}

/// Point the sessions of the worktree at `from` to its new location `to`, preserving `work_dirs`.
pub(crate) fn retarget_sessions(store: &Store, from: &str, to: &str, work_dirs: &[String]) -> Result<()> {
    let cwd = join_work_dir(to, work_dirs.first().map(String::as_str));
    store.write(|d| {
        for s in &mut d.sessions {
            if matches!(&s.scope, Scope::Worktree(p) if same_path(p, from)) {
                s.scope = Scope::Worktree(to.to_string());
                s.cwd = cwd.clone();
            }
            for es in &mut s.extra_scopes {
                if matches!(es, Scope::Worktree(p) if same_path(p, from)) {
                    *es = Scope::Worktree(to.to_string());
                }
            }
        }
        Ok(())
    })
}

/// Run `action` on the repository containing `repo_path` (any of its worktrees).
pub fn run(store: &Store, agents: &Agents, repo_path: &str, action: WorktreeAction) -> Result<ActionResult> {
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
            store.write(|d| {
                d.remove_worktree_work_dirs(&e.info.path);
                Ok(())
            })?;
            remove_code_workspace_file(store, &e.info.path);
            workspace::member_gone(store, &e.info.path)?;
            store.drop_sessions(|s| matches!(s, Scope::Worktree(p) if same_path(p, &e.info.path)))?;
            store.prune_extra_scopes(|s| matches!(s, Scope::Worktree(p) if same_path(p, &e.info.path)))?;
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
            let work_dirs = store.write(|d| Ok(d.move_worktree_work_dirs(&e.info.path, &to)))?;
            remove_code_workspace_file(store, &e.info.path);
            retarget_sessions(store, &e.info.path, &to, &work_dirs)?;
            workspace::member_moved(store, &e.info.path, &to)?;
            Ok(ActionResult { message: format!("已移动到 {to}"), path: Some(to) })
        }
        WorktreeAction::Prune => {
            let before: Vec<String> = git::worktrees(&rp)?.into_iter().map(|w| w.path).collect();
            git::git(&rp, &["worktree", "prune"])?;
            let after: Vec<String> = git::worktrees(&rp)?.into_iter().map(|w| w.path).collect();
            let pruned: Vec<String> = before.into_iter().filter(|p| !after.iter().any(|a| same_path(a, p))).collect();
            if !pruned.is_empty() {
                store.write(|d| {
                    for p in &pruned {
                        d.remove_worktree_work_dirs(p);
                    }
                    Ok(())
                })?;
                for p in &pruned {
                    remove_code_workspace_file(store, p);
                }
            }
            let removed = pruned.len();
            done(if removed == 0 { "没有需要清理的工作树".into() } else { format!("已清理 {removed} 个失效工作树") })
        }
        WorktreeAction::Repair => {
            git::git(&rp, &["worktree", "repair"])?;
            done("工作树链接已修复")
        }
        WorktreeAction::AddToWorkspace { path, workspace_id } => {
            let e = c.entry(&path)?;
            if !e.exists {
                bail!("工作树目录不存在");
            }
            let repo = c.repo.clone().ok_or("该仓库尚未导入 Orion Code，无法加入工作区")?;
            let ws = workspace::add_existing(store, &workspace_id, &repo.id, &e.info.path)?;
            done(format!("已加入工作区「{}」", ws.name))
        }
        WorktreeAction::SetWorkDirs { path, work_dirs } => {
            let e = c.entry(&path)?;
            if e.info.is_main || e.is_repo_root {
                bail!("不能修改主工作树或仓库自身的工作目录");
            }
            if !e.exists {
                bail!("工作树目录不存在");
            }
            let has_running = store.read(|d| {
                d.sessions.iter().any(|s| {
                    matches!(&s.scope, Scope::Worktree(p) if same_path(p, &e.info.path))
                        && crate::agent::is_running(agents, &s.id)
                })
            });
            if has_running {
                bail!("该工作树有正在运行的 AI 会话，请等待本轮结束后再修改工作目录");
            }
            let rels = resolve_work_dirs_input(&e.info.path, &work_dirs)?;
            for rel in &rels {
                let eff = join_work_dir(&e.info.path, Some(rel));
                if !Path::new(&eff).is_dir() {
                    bail!("工作目录不存在: {eff}");
                }
            }
            let primary_cwd = join_work_dir(&e.info.path, rels.first().map(String::as_str));
            let touched_ws = store.write(|d| {
                d.set_worktree_work_dirs(&e.info.path, rels.clone());
                for s in &mut d.sessions {
                    if matches!(&s.scope, Scope::Worktree(p) if same_path(p, &e.info.path)) {
                        s.cwd = primary_cwd.clone();
                    }
                }
                let repo_names: Vec<(String, String)> = d.repos.iter().map(|r| (r.id.clone(), r.name.clone())).collect();
                let mut touched = Vec::new();
                for w in &mut d.workspaces {
                    let mut hit = false;
                    let len = w.items.len();
                    for idx in 0..len {
                        if same_path(&w.items[idx].path, &e.info.path) && w.items[idx].work_dirs != rels {
                            w.items[idx].work_dirs = rels.clone();
                            let repo_name = repo_names
                                .iter()
                                .find(|(id, _)| id == &w.items[idx].repo_id)
                                .map(|(_, n)| n.as_str())
                                .unwrap_or(&w.items[idx].name)
                                .to_string();
                            let other_names: Vec<String> = w
                                .items
                                .iter()
                                .enumerate()
                                .filter(|(j, _)| *j != idx)
                                .map(|(_, item)| item.name.clone())
                                .collect();
                            w.items[idx].name = workspace::member_name(&repo_name, &w.items[idx].branch, &rels, false, &other_names);
                            hit = true;
                        }
                    }
                    if hit {
                        touched.push(w.clone());
                    }
                }
                Ok(touched)
            })?;
            touched_ws.iter().for_each(workspace::write_support_files);
            if rels.len() < 2 {
                remove_code_workspace_file(store, &e.info.path);
            }
            match rels.as_slice() {
                [] => done("已恢复为工作树根目录"),
                [only] => done(format!("工作目录已设为 {only}")),
                [first, ..] => done(format!("已配置 {} 个工作目录（主目录：{first}）", rels.len())),
            }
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
        let agents = Agents::default();
        let wt = root.join("app-feat");

        // add with a new branch
        let added = add(&store, &repo.path, AddWorktree { path: p(&wt), branch: "feat".into(), create_branch: true, base: Some("main".into()), work_dirs: vec![] }).unwrap();
        let l = list(&store, &repo.path).unwrap();
        assert_eq!(l.len(), 2);
        assert!(l[0].info.is_main && l[0].is_repo_root);
        let e = l.iter().find(|e| same_path(&e.info.path, &added)).unwrap();
        assert_eq!(e.info.branch.as_deref(), Some("feat"));
        assert!(e.exists && e.work_dir_exists && e.work_dirs.is_empty() && e.missing_work_dirs.is_empty() && e.workspaces.is_empty());
        assert_eq!(e.repo_id.as_deref(), Some(repo.id.as_str()));

        // the main worktree is protected
        assert!(run(&store, &agents, &repo.path, WorktreeAction::Remove { path: repo.path.clone(), force: true, delete_branch: false }).is_err());

        // lock / locked removal refused / unlock
        run(&store, &agents, &repo.path, WorktreeAction::Lock { path: added.clone(), reason: Some("wip".into()) }).unwrap();
        let e = Ctx::load(&store, &repo.path).unwrap().entry(&added).unwrap();
        assert!(e.info.locked && e.info.lock_reason.as_deref() == Some("wip"));
        assert!(run(&store, &agents, &repo.path, WorktreeAction::Remove { path: added.clone(), force: false, delete_branch: false }).is_err());
        run(&store, &agents, &repo.path, WorktreeAction::Unlock { path: added.clone() }).unwrap();

        // move
        let moved = root.join("elsewhere").join("feat");
        let r = run(&store, &agents, &repo.path, WorktreeAction::Move { path: added.clone(), new_path: p(&moved) }).unwrap();
        assert_eq!(r.path.as_deref(), Some(p(&moved).as_str()));
        // commands also work when invoked from a linked worktree
        assert_eq!(list(&store, &p(&moved)).unwrap().len(), 2);
        assert!(moved.join(".git").exists() && !wt.exists());

        // add to a workspace: it stays where it is
        let ws_dir = root.join("ws");
        let ws = Workspace { id: new_id(), name: "ws".into(), path: p(&ws_dir), created_at: now_ms(), items: vec![] };
        store.write(|d| {
            d.workspaces.push(ws.clone());
            Ok(())
        })
        .unwrap();
        run(&store, &agents, &repo.path, WorktreeAction::AddToWorkspace { path: p(&moved), workspace_id: ws.id.clone() }).unwrap();
        let item = store.read(|d| d.workspaces[0].items[0].clone());
        assert_eq!(item.name, "app");
        assert_eq!(item.branch, "feat");
        assert_eq!(item.path, p(&moved));
        assert!(!item.created_branch && !item.created_worktree);
        assert!(moved.join(".git").exists() && !ws_dir.join("app").exists());
        let agents_md = std::fs::read_to_string(ws_dir.join("AGENTS.md")).unwrap();
        assert!(agents_md.contains(&p(&moved)), "{agents_md}");
        // adding it twice is refused
        assert!(run(&store, &agents, &repo.path, WorktreeAction::AddToWorkspace { path: p(&moved), workspace_id: ws.id.clone() }).is_err());
        let e = Ctx::load(&store, &repo.path).unwrap().entry(&item.path).unwrap();
        assert_eq!(e.workspaces.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), vec![ws.id.as_str()]);

        // members can be moved; the workspace follows
        let moved2 = root.join("again");
        run(&store, &agents, &repo.path, WorktreeAction::Move { path: item.path.clone(), new_path: p(&moved2) }).unwrap();
        let item = store.read(|d| d.workspaces[0].items[0].clone());
        assert_eq!(item.path, p(&moved2));
        assert!(std::fs::read_to_string(ws_dir.join("AGENTS.md")).unwrap().contains(&p(&moved2)));

        // remove with branch deletion also drops the workspace item
        let msg = run(&store, &agents, &repo.path, WorktreeAction::Remove { path: item.path.clone(), force: false, delete_branch: true }).unwrap();
        assert!(msg.message.contains("feat"), "{}", msg.message);
        assert!(store.read(|d| d.workspaces[0].items.is_empty()));
        assert!(!git::git_ok(Path::new(&repo.path), &["show-ref", "--verify", "--quiet", "refs/heads/feat"]));
        assert_eq!(list(&store, &repo.path).unwrap().len(), 1);

        // prune a worktree whose directory was deleted by hand
        let gone = root.join("gone");
        add(&store, &repo.path, AddWorktree { path: p(&gone), branch: "main".into(), create_branch: false, base: None, work_dirs: vec![] }).unwrap_err(); // main is checked out
        add(&store, &repo.path, AddWorktree { path: p(&gone), branch: "tmp".into(), create_branch: true, base: None, work_dirs: vec![] }).unwrap();
        std::fs::remove_dir_all(&gone).unwrap();
        let l = list(&store, &repo.path).unwrap();
        assert!(l.iter().any(|e| !e.exists && e.info.prunable));
        assert_eq!(run(&store, &agents, &repo.path, WorktreeAction::Prune).unwrap().message, "已清理 1 个失效工作树");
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
        let agents = Agents::default();
        let wt = add(&store, &repo.path, AddWorktree { path: p(&root.join("app-wt")), branch: "wt".into(), create_branch: true, base: None, work_dirs: vec![] }).unwrap();
        // a trailing slash is normalised away
        let sid = worktree_session(&store, &format!("{wt}/"));
        let scope_of = |id: &str| store.read(|d| d.sessions.iter().find(|s| s.id == id).map(|s| (s.scope.clone(), s.cwd.clone())));
        assert_eq!(scope_of(&sid), Some((Scope::Worktree(wt.clone()), wt.clone())));

        // moving the worktree carries its sessions along
        let moved = p(&root.join("moved"));
        run(&store, &agents, &repo.path, WorktreeAction::Move { path: wt.clone(), new_path: moved.clone() }).unwrap();
        assert_eq!(scope_of(&sid), Some((Scope::Worktree(moved.clone()), moved.clone())));

        // removing it deletes them
        run(&store, &agents, &repo.path, WorktreeAction::Remove { path: moved.clone(), force: true, delete_branch: false }).unwrap();
        assert_eq!(scope_of(&sid), None);

        // a missing directory can't host a new session
        assert!(crate::agent::create(
            &store,
            crate::agent::CreateSession { scope: Scope::Worktree(moved), agent: "claude".into(), title: None, model: None, effort: None, fast: None, access: None },
        )
        .is_err());

        // removing the repo drops the sessions of its remaining worktrees
        let wt2 = add(&store, &repo.path, AddWorktree { path: p(&root.join("app-wt2")), branch: "wt2".into(), create_branch: true, base: None, work_dirs: vec![] }).unwrap();
        let sid2 = worktree_session(&store, &wt2);
        crate::repos::remove(&store, &repo.id).unwrap();
        assert_eq!(scope_of(&sid2), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn workspaces_use_members_in_place() {
        use crate::workspace::{create, delete, remove_item, CreateWorkspace, ItemSpec};
        let (root, store, repo) = setup();
        let wt = add(&store, &repo.path, AddWorktree { path: p(&root.join("app-wt")), branch: "wt".into(), create_branch: true, base: None, work_dirs: vec![] }).unwrap();
        let sid = worktree_session(&store, &wt);
        let existing = |path: &str, repo_id: &str| ItemSpec { repo_id: repo_id.into(), branch: String::new(), create_branch: false, base: None, existing: Some(path.into()), path: None, work_dirs: vec![] };
        let fresh = |branch: &str| ItemSpec { repo_id: repo.id.clone(), branch: branch.into(), create_branch: true, base: None, existing: None, path: None, work_dirs: vec![] };

        // a failure later in the list deletes the worktrees made so far and leaves the others alone
        let bad = CreateWorkspace { name: "ws1".into(), items: vec![existing(&wt, &repo.id), fresh("ws1-new"), existing("/nowhere", "missing-repo")] };
        assert!(create(&store, bad).is_err());
        assert!(Path::new(&wt).join(".git").exists());
        assert!(store.read(|d| d.workspaces.is_empty()));
        assert_eq!(list(&store, &repo.path).unwrap().len(), 2);

        // a worktree of another repository is refused
        let wrong = CreateWorkspace { name: "ws2".into(), items: vec![existing(&root.join("x").to_string_lossy(), &repo.id)] };
        assert!(create(&store, wrong).is_err());

        // the repository folder, an existing worktree and a new worktree, each where it is
        let ws = create(&store, CreateWorkspace { name: "ws3".into(), items: vec![existing(&repo.path, &repo.id), existing(&wt, &repo.id), fresh("feat/x")] }).unwrap();
        let names: Vec<_> = ws.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["app", "app-wt", "app-feat-x"]);
        assert_eq!(ws.items[0].path, repo.path);
        assert_eq!(ws.items[1].path, wt);
        let new_wt = ws.items[2].path.clone();
        assert_eq!(new_wt, p(&root.join("app.worktrees").join("feat-x")));
        assert!(ws.items[2].created_worktree && ws.items[2].created_branch && !ws.items[1].created_worktree);
        let ws_dir = root.join("data").join("workspaces").join(&ws.id);
        assert_eq!(ws.path, p(&ws_dir));
        let mut entries: Vec<_> = std::fs::read_dir(&ws_dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        entries.sort();
        assert_eq!(entries, vec!["AGENTS.md", "CLAUDE.md", "ws3.code-workspace"]);
        // the worktree's own sessions are untouched
        let scope_of = |id: &str| store.read(|d| d.sessions.iter().find(|s| s.id == id).map(|s| s.scope.clone()));
        assert_eq!(scope_of(&sid), Some(Scope::Worktree(wt.clone())));
        // the worktree can be in another workspace too
        let ws4 = create(&store, CreateWorkspace { name: "ws4".into(), items: vec![existing(&wt, &repo.id)] }).unwrap();
        assert_eq!(list(&store, &wt).unwrap().iter().find(|e| same_path(&e.info.path, &wt)).unwrap().workspaces.len(), 2);

        // detaching a member leaves it on disk
        remove_item(&store, &ws.id, &wt, true, true).unwrap();
        assert!(Path::new(&wt).join(".git").exists());

        // deleting the workspace deletes only what was made for it, when asked
        delete(&store, &ws.id, true).unwrap();
        assert!(!Path::new(&new_wt).exists());
        assert!(!git::git_ok(Path::new(&repo.path), &["show-ref", "--verify", "--quiet", "refs/heads/feat/x"]));
        assert!(Path::new(&repo.path).join(".git").exists() && Path::new(&wt).exists());
        assert!(!ws_dir.exists());
        delete(&store, &ws4.id, false).unwrap();
        assert!(Path::new(&wt).exists() && !Path::new(&ws4.path).exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_non_empty_or_relative_targets() {
        let (root, store, repo) = setup();
        let spec = |path: String| AddWorktree { path, branch: "x".into(), create_branch: true, base: None, work_dirs: vec![] };
        assert!(add(&store, &repo.path, spec("relative/dir".into())).is_err());
        assert!(add(&store, &repo.path, spec(repo.path.clone())).is_err());
        // an empty existing dir is fine
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        add(&store, &repo.path, spec(p(&empty))).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extra_scopes_follow_moves_and_prune_on_removal() {
        let (root, store, repo) = setup();
        let repo2_dir = root.join("lib");
        std::fs::create_dir_all(&repo2_dir).unwrap();
        sh(&repo2_dir, &["init", "-q", "-b", "main"]);
        sh(&repo2_dir, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let repo2 = Repo { id: new_id(), name: "lib".into(), path: p(&repo2_dir), origin_url: None, added_at: now_ms(), run_configs: vec![] };
        store
            .write(|d| {
                d.repos.push(repo2.clone());
                Ok(())
            })
            .unwrap();
        let wt = add(&store, &repo2.path, AddWorktree { path: p(&root.join("lib-wt")), branch: "wt".into(), create_branch: true, base: None, work_dirs: vec![] }).unwrap();
        let ws = workspace::create(
            &store,
            workspace::CreateWorkspace {
                name: "ws".into(),
                items: vec![workspace::ItemSpec { repo_id: repo2.id.clone(), branch: String::new(), create_branch: false, base: None, existing: Some(repo2.path.clone()), path: None, work_dirs: vec![] }],
            },
        )
        .unwrap();

        let agents = crate::agent::Agents::default();
        let host = crate::agent::create(
            &store,
            crate::agent::CreateSession { scope: Scope::Repo(repo.id.clone()), agent: "claude".into(), title: None, model: None, effort: None, fast: None, access: None },
        )
        .unwrap();
        crate::agent::add_extra_scopes(
            &store,
            &agents,
            &host.id,
            vec![Scope::Worktree(wt.clone()), Scope::Workspace(ws.id.clone()), Scope::Repo(repo2.id.clone())],
        )
        .unwrap();
        let extras_of = |id: &str| store.read(|d| d.sessions.iter().find(|s| s.id == id).map(|s| s.extra_scopes.clone()));

        // Moving the worktree retargets the extra_scopes entry.
        let moved = p(&root.join("lib-wt-moved"));
        run(&store, &agents, &repo2.path, WorktreeAction::Move { path: wt.clone(), new_path: moved.clone() }).unwrap();
        assert_eq!(extras_of(&host.id), Some(vec![Scope::Worktree(moved.clone()), Scope::Workspace(ws.id.clone()), Scope::Repo(repo2.id.clone())]));

        // Removing the worktree prunes it from host's extra_scopes without deleting host.
        run(&store, &agents, &repo2.path, WorktreeAction::Remove { path: moved, force: true, delete_branch: false }).unwrap();
        assert_eq!(extras_of(&host.id), Some(vec![Scope::Workspace(ws.id.clone()), Scope::Repo(repo2.id.clone())]));

        // Deleting the workspace prunes it from host's extra_scopes.
        workspace::delete(&store, &ws.id, false).unwrap();
        assert_eq!(extras_of(&host.id), Some(vec![Scope::Repo(repo2.id.clone())]));

        // Removing repo2 prunes it from host's extra_scopes without blocking removal.
        crate::repos::remove(&store, &repo2.id).unwrap();
        assert_eq!(extras_of(&host.id), Some(vec![]));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dir_labels_disambiguates_collisions() {
        assert_eq!(dir_labels(&["services/payment".into(), "packages/shared".into()]), vec!["payment", "shared"]);
        assert_eq!(dir_labels(&["services/api".into(), "apps/api".into()]), vec!["services-api", "apps-api"]);
        assert_eq!(
            dir_labels(&["a/b/api".into(), "a/c/api".into(), "packages/shared".into()]),
            vec!["b-api", "c-api", "shared"]
        );
        assert_eq!(dir_labels(&["api".into(), "services/api".into()]), vec!["api", "services-api"]);
    }

    #[test]
    fn worktree_multi_work_dirs_lifecycle_and_workspace_inheritance() {
        let (root, store, repo) = setup();
        let agents = Agents::default();
        let repo_dir = PathBuf::from(&repo.path);
        // Create subprojects inside the monorepo and commit them.
        std::fs::create_dir_all(repo_dir.join("services/payment")).unwrap();
        std::fs::create_dir_all(repo_dir.join("services/billing")).unwrap();
        std::fs::create_dir_all(repo_dir.join("packages/shared")).unwrap();
        std::fs::create_dir_all(repo_dir.join("apps/payment")).unwrap();
        std::fs::write(repo_dir.join("services/payment/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(repo_dir.join("services/billing/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(repo_dir.join("packages/shared/lib.rs"), "pub fn ok() {}\n").unwrap();
        std::fs::write(repo_dir.join("apps/payment/index.ts"), "export {};\n").unwrap();
        sh(&repo_dir, &["add", "."]);
        sh(&repo_dir, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "add subprojects"]);

        // Reject invalid, root+subdir mix, or nonexistent work_dirs before creating a worktree.
        let bad_wt = root.join("bad-wt");
        assert!(add(&store, &repo.path, AddWorktree { path: p(&bad_wt), branch: "bad".into(), create_branch: true, base: None, work_dirs: vec!["../escape".into()] }).is_err());
        assert!(add(&store, &repo.path, AddWorktree { path: p(&bad_wt), branch: "bad".into(), create_branch: true, base: None, work_dirs: vec!["services/payment".into(), "services/missing".into()] }).is_err());
        assert!(add(&store, &repo.path, AddWorktree { path: p(&bad_wt), branch: "bad".into(), create_branch: true, base: None, work_dirs: vec![".".into(), "services/payment".into()] }).is_err());
        assert!(!bad_wt.exists());

        // Create worktree with multiple initial work_dirs (normalised + deduplicated, order preserved).
        let wt1_path = root.join("wt-pay");
        let wt1 = add(
            &store,
            &repo.path,
            AddWorktree {
                path: p(&wt1_path),
                branch: "feat/pay".into(),
                create_branch: true,
                base: None,
                work_dirs: vec!["./services\\payment/".into(), "packages/shared".into(), "services/payment".into()],
            },
        )
        .unwrap();
        let e = list(&store, &repo.path).unwrap().into_iter().find(|e| same_path(&e.info.path, &wt1)).unwrap();
        assert_eq!(e.work_dirs, vec!["services/payment", "packages/shared"]);
        assert!(e.missing_work_dirs.is_empty());
        assert!(e.work_dir_exists);

        // Virtual mounts for the multi-dir worktree and VS Code multi-root workspace file.
        let wt_mounts = mounts(&store, &format!("{}{}", VIRTUAL_ROOT, wt1)).unwrap();
        assert_eq!(
            wt_mounts,
            vec![
                ("payment".to_string(), p(&wt1_path.join("services/payment"))),
                ("shared".to_string(), p(&wt1_path.join("packages/shared"))),
            ]
        );
        let wt_code_ws = write_code_workspace_file(&store, &wt1).unwrap();
        let wt_code_ws_text = std::fs::read_to_string(&wt_code_ws).unwrap();
        assert!(wt_code_ws_text.contains(&p(&wt1_path.join("services/payment"))));
        assert!(wt_code_ws_text.contains(&p(&wt1_path.join("packages/shared"))));

        // Session created on wt1 keeps scope = Scope::Worktree(wt_root) and cwd = first work_dir.
        let sid = worktree_session(&store, &wt1);
        let sess = store.read(|d| d.sessions.iter().find(|s| s.id == sid).cloned()).unwrap();
        assert_eq!(sess.scope, Scope::Worktree(wt1.clone()));
        assert_eq!(sess.cwd, p(&wt1_path.join("services/payment")));

        // Session targets include both configured working directories under the same git root.
        let targets = crate::agent::session_targets(&store, &sess);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].work_path, p(&wt1_path.join("services/payment")));
        assert_eq!(targets[1].work_path, p(&wt1_path.join("packages/shared")));
        assert_eq!(targets[0].git_path, wt1);
        assert_eq!(targets[1].git_path, wt1);

        // Integrating multi-dir wt1 into a workspace inherits all work_dirs and expands mounts/support files.
        let ws = workspace::create(
            &store,
            workspace::CreateWorkspace {
                name: "mono-ws".into(),
                items: vec![workspace::ItemSpec { repo_id: repo.id.clone(), branch: String::new(), create_branch: false, base: None, existing: Some(wt1.clone()), path: None, work_dirs: vec![] }],
            },
        )
        .unwrap();
        assert_eq!(ws.items[0].name, "app");
        assert_eq!(ws.items[0].path, wt1);
        assert_eq!(ws.items[0].work_dirs, vec!["services/payment", "packages/shared"]);
        assert_eq!(
            ws.items[0].effective_paths(),
            vec![p(&wt1_path.join("services/payment")), p(&wt1_path.join("packages/shared"))]
        );
        let agents_md = std::fs::read_to_string(Path::new(&ws.path).join("AGENTS.md")).unwrap();
        assert!(agents_md.contains(&p(&wt1_path.join("services/payment"))), "{agents_md}");
        assert!(agents_md.contains(&p(&wt1_path.join("packages/shared"))), "{agents_md}");
        let code_ws = std::fs::read_to_string(workspace::code_workspace_file(&ws)).unwrap();
        assert!(code_ws.contains(&p(&wt1_path.join("services/payment"))), "{code_ws}");
        assert!(code_ws.contains(&p(&wt1_path.join("packages/shared"))), "{code_ws}");
        let ws_mounts = workspace::mounts(&store, &format!("{}{}", workspace::VIRTUAL_ROOT, ws.id)).unwrap();
        assert_eq!(
            ws_mounts,
            vec![
                ("app-payment".to_string(), p(&wt1_path.join("services/payment"))),
                ("app-shared".to_string(), p(&wt1_path.join("packages/shared"))),
            ]
        );

        // Reordering/modifying work_dirs (including absolute paths and colliding leaf names) syncs sessions & workspaces.
        let billing_abs = p(&wt1_path.join("services/billing"));
        run(
            &store,
            &agents,
            &repo.path,
            WorktreeAction::SetWorkDirs {
                path: wt1.clone(),
                work_dirs: vec![billing_abs.clone(), "services/payment".into(), "apps/payment".into()],
            },
        )
        .unwrap();
        assert_eq!(store.read(|d| d.worktree_work_dirs(&wt1)), vec!["services/billing", "services/payment", "apps/payment"]);
        assert_eq!(store.read(|d| d.sessions.iter().find(|s| s.id == sid).unwrap().cwd.clone()), billing_abs);
        let ws_mounts2 = workspace::mounts(&store, &format!("{}{}", workspace::VIRTUAL_ROOT, ws.id)).unwrap();
        assert_eq!(
            ws_mounts2,
            vec![
                ("app-billing".to_string(), billing_abs.clone()),
                ("app-services-payment".to_string(), p(&wt1_path.join("services/payment"))),
                ("app-apps-payment".to_string(), p(&wt1_path.join("apps/payment"))),
            ]
        );
        assert!(std::fs::read_to_string(Path::new(&ws.path).join("AGENTS.md")).unwrap().contains(&billing_abs));

        // Switching to a single dir updates workspace item name to app-billing and removes multi-dir code-workspace file.
        run(&store, &agents, &repo.path, WorktreeAction::SetWorkDirs { path: wt1.clone(), work_dirs: vec!["services/billing".into()] }).unwrap();
        assert_eq!(store.read(|d| d.workspaces.iter().find(|w| w.id == ws.id).unwrap().items[0].name.clone()), "app-billing");
        assert!(!wt_code_ws.exists());

        // Reject absolute path outside worktree, nonexistent subdir, root+subdir mix, and repo root changes.
        assert!(run(&store, &agents, &repo.path, WorktreeAction::SetWorkDirs { path: wt1.clone(), work_dirs: vec![p(&root)] }).is_err());
        assert!(run(&store, &agents, &repo.path, WorktreeAction::SetWorkDirs { path: wt1.clone(), work_dirs: vec!["services/nope".into()] }).is_err());
        assert!(run(&store, &agents, &repo.path, WorktreeAction::SetWorkDirs { path: wt1.clone(), work_dirs: vec![wt1.clone(), "services/billing".into()] }).is_err());
        assert!(run(&store, &agents, &repo.path, WorktreeAction::SetWorkDirs { path: repo.path.clone(), work_dirs: vec!["services/billing".into()] }).is_err());

        // Set 2 dirs, delete one on disk -> missing_work_dirs reports only the missing one.
        run(
            &store,
            &agents,
            &repo.path,
            WorktreeAction::SetWorkDirs { path: wt1.clone(), work_dirs: vec!["services/billing".into(), "packages/shared".into()] },
        )
        .unwrap();
        std::fs::remove_dir_all(wt1_path.join("packages/shared")).unwrap();
        let e_partial = list(&store, &repo.path).unwrap().into_iter().find(|e| same_path(&e.info.path, &wt1)).unwrap();
        assert_eq!(e_partial.missing_work_dirs, vec!["packages/shared"]);
        assert!(!e_partial.work_dir_exists);
        // Restore deleted dir for move test.
        std::fs::create_dir_all(wt1_path.join("packages/shared")).unwrap();

        // Moving wt1 preserves all work_dirs and updates session cwd + workspace files.
        let moved = root.join("wt-pay-moved");
        run(&store, &agents, &repo.path, WorktreeAction::Move { path: wt1.clone(), new_path: p(&moved) }).unwrap();
        let moved_billing = p(&moved.join("services/billing"));
        let moved_shared = p(&moved.join("packages/shared"));
        assert_eq!(store.read(|d| d.worktree_work_dirs(&p(&moved))), vec!["services/billing", "packages/shared"]);
        assert_eq!(store.read(|d| d.sessions.iter().find(|s| s.id == sid).unwrap().cwd.clone()), moved_billing);
        let moved_agents_md = std::fs::read_to_string(Path::new(&ws.path).join("AGENTS.md")).unwrap();
        assert!(moved_agents_md.contains(&moved_billing));
        assert!(moved_agents_md.contains(&moved_shared));

        // Resetting work_dirs to empty restores root.
        run(&store, &agents, &repo.path, WorktreeAction::SetWorkDirs { path: p(&moved), work_dirs: vec![] }).unwrap();
        assert!(store.read(|d| d.worktree_work_dirs(&p(&moved))).is_empty());
        assert_eq!(store.read(|d| d.sessions.iter().find(|s| s.id == sid).unwrap().cwd.clone()), p(&moved));
        assert!(store.read(|d| d.workspaces.iter().find(|w| w.id == ws.id).unwrap().items[0].work_dirs.is_empty()));

        // Setting work_dirs again and removing worktree cleans up worktree_dirs and code-workspace file.
        run(
            &store,
            &agents,
            &repo.path,
            WorktreeAction::SetWorkDirs { path: p(&moved), work_dirs: vec!["services/payment".into(), "packages/shared".into()] },
        )
        .unwrap();
        let moved_cws = write_code_workspace_file(&store, &p(&moved)).unwrap();
        assert!(moved_cws.exists());
        run(&store, &agents, &repo.path, WorktreeAction::Remove { path: p(&moved), force: true, delete_branch: true }).unwrap();
        assert!(store.read(|d| d.worktree_dirs.is_empty()));
        assert!(!moved_cws.exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
