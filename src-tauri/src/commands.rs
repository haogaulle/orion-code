use crate::agent::{self, Agents};
use crate::error::{blocking, Result};
use crate::git::{self, branches::GitAction};
use crate::store::{Repo, RunConfig, Scope, SessionMeta, Settings, Store, Workspace};
use crate::{files, open, repos, terminal, workspace, worktrees};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

type S<'a> = State<'a, Store>;

fn store(app: &AppHandle) -> State<'_, Store> {
    app.state::<Store>()
}

// ---------- app state ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    repos: Vec<Repo>,
    workspaces: Vec<Workspace>,
    sessions: Vec<SessionMeta>,
    settings: Settings,
    running: Vec<String>,
}

#[tauri::command]
pub async fn app_snapshot(app: AppHandle) -> Result<Snapshot> {
    let a = app.clone();
    blocking(move || workspace::refresh(&store(&a))).await?;
    let st = store(&app);
    let agents = app.state::<Arc<Agents>>();
    Ok(st.read(|d| Snapshot {
        repos: d.repos.clone(),
        workspaces: d.workspaces.clone(),
        sessions: d.sessions.clone(),
        settings: d.settings.clone(),
        running: d.sessions.iter().filter(|s| agent::is_running(&agents, &s.id)).map(|s| s.id.clone()).collect(),
    }))
}

#[tauri::command]
pub fn settings_update(app: AppHandle, store: S<'_>, mut settings: Settings) -> Result<Settings> {
    settings.theme = crate::store::normalize_theme(&settings.theme).into();
    let saved = store.write(|d| {
        d.settings = settings;
        Ok(d.settings.clone())
    })?;
    crate::apply_window_theme(&app, &saved.theme);
    Ok(saved)
}

#[tauri::command]
pub fn window_set_theme(app: AppHandle, theme: String) {
    crate::apply_window_theme(&app, &theme);
}

#[tauri::command]
pub async fn agents_check(app: AppHandle) -> Result<Vec<agent::AgentStatus>> {
    let (c, x, a) = store(&app).read(|d| (d.settings.claude_bin.clone(), d.settings.codex_bin.clone(), d.settings.antigravity_bin.clone()));
    blocking(move || Ok(vec![agent::check(&c, "claude"), agent::check(&x, "codex"), agent::check(&a, "antigravity")])).await
}

// ---------- repos ----------

#[tauri::command]
pub async fn repo_add_local(app: AppHandle, path: String, init: bool) -> Result<Repo> {
    blocking(move || repos::add_local(&store(&app), &path, init)).await
}

#[tauri::command]
pub async fn repo_clone(app: AppHandle, task_id: String, url: String, parent: Option<String>, name: Option<String>) -> Result<Repo> {
    let a = app.clone();
    repos::clone(a, &store(&app), task_id, url, parent, name).await
}

#[tauri::command]
pub fn repo_remove(store: S<'_>, id: String) -> Result<()> {
    repos::remove(&store, &id)
}

#[tauri::command]
pub async fn repo_overview(path: String) -> Result<repos::RepoOverview> {
    blocking(move || repos::overview(&PathBuf::from(path))).await
}

/// Replace a repository's run configurations (also used by its worktrees and workspaces).
#[tauri::command]
pub fn repo_set_run_configs(store: S<'_>, id: String, configs: Vec<RunConfig>) -> Result<Repo> {
    let mut clean = Vec::with_capacity(configs.len());
    for mut c in configs {
        c.name = c.name.trim().to_string();
        c.command = c.command.trim().to_string();
        if c.command.is_empty() {
            continue;
        }
        let Some(cwd) = agent::runcmd::clean_cwd(&c.cwd) else {
            crate::bail!("「{}」的运行目录必须是仓库内的相对路径", if c.name.is_empty() { &c.command } else { &c.name });
        };
        c.cwd = cwd;
        if c.name.is_empty() {
            c.name = c.command.lines().next().unwrap_or_default().to_string();
        }
        if c.id.is_empty() {
            c.id = crate::store::new_id();
        }
        clean.push(c);
    }
    store.write(|d| {
        let r = d.repos.iter_mut().find(|r| r.id == id).ok_or("仓库不存在")?;
        r.run_configs = clean;
        Ok(r.clone())
    })
}

/// Ask an agent which commands start the project in `path`.
#[tauri::command]
pub async fn run_config_generate(app: AppHandle, task_id: String, path: String, agent: Option<String>) -> Result<Vec<RunConfig>> {
    let (agent, bin, shell) = store(&app).read(|d| {
        let s = &d.settings;
        let agent = agent
            .filter(|a| agent::is_valid_agent(a))
            .unwrap_or_else(|| if agent::is_valid_agent(&s.default_agent) { s.default_agent.clone() } else { "claude".into() });
        let bin = s.bin_of(&agent);
        (agent, bin, s.terminal_shell.clone())
    });
    agent::runcmd::generate(agent::runcmd::GenerateInput { task_id, repo: path, agent: &agent, bin: &bin, shell: &shell }).await
}

#[tauri::command]
pub fn run_config_cancel(task_id: String) -> bool {
    agent::oneshot::cancel(&task_id)
}

// ---------- workspaces ----------

#[tauri::command]
pub async fn workspace_create(app: AppHandle, input: workspace::CreateWorkspace) -> Result<Workspace> {
    blocking(move || workspace::create(&store(&app), input)).await
}

#[tauri::command]
pub async fn workspace_add_item(app: AppHandle, id: String, item: workspace::ItemSpec) -> Result<Workspace> {
    blocking(move || workspace::add_item(&store(&app), &id, item)).await
}

/// Take a member out of a workspace; `delete_worktree` also deletes a worktree that was created for it.
#[tauri::command]
pub async fn workspace_remove_item(app: AppHandle, id: String, path: String, delete_worktree: bool, delete_branch: bool) -> Result<Workspace> {
    blocking(move || {
        let _lease = crate::activity::Lease::take([&path])?;
        workspace::remove_item(&store(&app), &id, &path, delete_worktree, delete_branch)
    }).await
}

/// `delete_worktrees`: also delete the worktrees (and branches) created for the workspace.
#[tauri::command]
pub async fn workspace_delete(app: AppHandle, id: String, delete_worktrees: bool) -> Result<()> {
    blocking(move || {
        let store = store(&app);
        let paths = store.read(|d| d.workspaces.iter().filter(|w| w.id == id)
            .flat_map(|w| w.items.iter().map(|i| i.path.clone())).collect::<Vec<_>>());
        let _lease = crate::activity::Lease::take(paths)?;
        workspace::delete(&store, &id, delete_worktrees)
    }).await
}

#[tauri::command]
pub async fn workspace_rename(app: AppHandle, id: String, name: String) -> Result<Workspace> {
    blocking(move || workspace::rename(&store(&app), &id, &name)).await
}

// ---------- worktrees of a repo (`path`: any worktree of it) ----------

#[tauri::command]
pub async fn worktree_list(app: AppHandle, path: String) -> Result<Vec<worktrees::WorktreeEntry>> {
    blocking(move || worktrees::list(&store(&app), &path)).await
}

#[tauri::command]
pub async fn worktree_add(app: AppHandle, path: String, input: worktrees::AddWorktree) -> Result<String> {
    blocking(move || worktrees::add(&store(&app), &path, input)).await
}

#[tauri::command]
pub async fn worktree_action(app: AppHandle, path: String, action: worktrees::WorktreeAction) -> Result<worktrees::ActionResult> {
    blocking(move || {
        let agents = app.state::<Arc<Agents>>();
        use worktrees::WorktreeAction::*;
        let _lease = match &action {
            Remove { path, .. } | Move { path, .. } | SetWorkDirs { path, .. } => Some(crate::activity::Lease::take([path])?),
            _ => None,
        };
        worktrees::run(&store(&app), &agents, &path, action)
    })
    .await
}

// ---------- open with ----------

/// `target`: "explorer" or an opener id. For workspaces (or multi-workdir worktrees) opened
/// in VS Code, a generated `.code-workspace` file is used so every directory opens as a root.
#[tauri::command]
pub fn open_path(store: S<'_>, path: String, target: String, workspace_id: Option<String>, worktree_path: Option<String>) -> Result<()> {
    if target == "explorer" {
        return open::reveal(&path);
    }
    let opener = store
        .read(|d| d.settings.openers.iter().find(|o| o.id == target).cloned())
        .ok_or("未找到打开方式")?;
    let mut p = path;
    if opener.id == "vscode" {
        if let Some(ws) = workspace_id.and_then(|id| store.read(|d| d.workspaces.iter().find(|w| w.id == id).cloned())) {
            let f = workspace::code_workspace_file(&ws);
            if f.exists() {
                p = f.to_string_lossy().into_owned();
            }
        } else if let Some(wt) = worktree_path {
            if let Some(f) = worktrees::write_code_workspace_file(&store, &wt) {
                p = f.to_string_lossy().into_owned();
            }
        }
    }
    open::open_with(&opener, &p)
}

#[tauri::command]
pub fn open_url(url: String) -> Result<()> {
    open::open_url(&url)
}

// ---------- git ----------

#[tauri::command]
pub async fn git_branches(path: String) -> Result<git::branches::BranchList> {
    blocking(move || git::branches::list(&PathBuf::from(path))).await
}

#[tauri::command]
pub async fn git_log(
    path: String,
    revs: Option<Vec<String>>,
    include_remotes: Option<bool>,
    active_days: Option<u32>,
    since_days: Option<u32>,
    limit: usize,
    search: Option<String>,
) -> Result<git::log::LogResult> {
    blocking(move || {
        git::log::log(
            &PathBuf::from(path),
            revs.as_deref(),
            include_remotes.unwrap_or(true),
            active_days,
            since_days,
            limit.clamp(1, 50_000),
            search.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn git_commit_detail(path: String, hash: String) -> Result<git::log::CommitDetail> {
    blocking(move || git::log::detail(&PathBuf::from(path), &hash)).await
}

#[tauri::command]
pub async fn git_commit_file_diff(path: String, hash: String, file: String) -> Result<String> {
    blocking(move || git::diff::commit_file_diff(&PathBuf::from(path), &hash, &file)).await
}

#[tauri::command]
pub async fn git_status(path: String) -> Result<Vec<git::status::ChangedFile>> {
    blocking(move || git::status::status(&PathBuf::from(path))).await
}

#[tauri::command]
pub async fn git_file_diff(path: String, file: String) -> Result<String> {
    blocking(move || git::diff::working_file_diff(&PathBuf::from(path), &file)).await
}

#[tauri::command]
pub async fn git_op_state(path: String) -> Result<Option<git::op::RepoOp>> {
    blocking(move || git::op::detect(&PathBuf::from(path))).await
}

#[tauri::command]
pub async fn git_action(path: String, action: GitAction) -> Result<String> {
    blocking(move || {
        let _lease = crate::activity::Lease::take([&path])?;
        git::branches::run(&PathBuf::from(path), action)
    }).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoChanges {
    name: String,
    path: String,
    branch: Option<String>,
    files: Vec<git::status::ChangedFile>,
    error: Option<String>,
    /// A merge / rebase / cherry-pick / revert in progress.
    op: Option<git::op::RepoOp>,
    /// True when this working tree comes from a session's attached `extra_scopes`.
    extra: bool,
}

/// Working-tree changes for every repo/worktree within a scope (and, when `session_id`
/// is given, any extra working directories attached to that session).
#[tauri::command]
pub async fn scope_changes(app: AppHandle, scope: Scope, session_id: Option<String>) -> Result<Vec<RepoChanges>> {
    let st = store(&app);
    let raw_targets: Vec<agent::SessionTarget> = match session_id
        .as_deref()
        .and_then(|sid| st.read(|d| d.sessions.iter().find(|s| s.id == sid).cloned()))
    {
        Some(meta) => agent::session_targets(&st, &meta),
        None => agent::scope_targets(&st, &scope),
    };
    let mut targets: Vec<agent::SessionTarget> = Vec::new();
    for t in raw_targets {
        if !targets.iter().any(|x| worktrees::same_path(&x.git_path, &t.git_path)) {
            targets.push(t);
        }
    }
    blocking(move || {
        let handles: Vec<_> = targets
            .into_iter()
            .map(|t| {
                std::thread::spawn(move || {
                    let p = PathBuf::from(&t.git_path);
                    let (files, error) = match git::status::status(&p) {
                        Ok(f) => (f, None),
                        Err(e) => (vec![], Some(e.to_string())),
                    };
                    let op = git::op::detect(&p).ok().flatten();
                    RepoChanges { branch: git::current_branch(&p), name: t.name, path: t.git_path, files, error, op, extra: t.extra }
                })
            })
            .collect();
        Ok(handles.into_iter().filter_map(|h| h.join().ok()).collect())
    })
    .await
}

// ---------- sessions ----------

#[tauri::command]
pub fn session_create(store: S<'_>, input: agent::CreateSession) -> Result<SessionMeta> {
    agent::create(&store, input)
}

/// Async + blocking pool: reading a long transcript from disk must not stall
/// the UI thread (sync commands run on the main thread).
#[tauri::command]
pub async fn session_detail(app: AppHandle, id: String) -> Result<agent::SessionDetail> {
    blocking(move || agent::detail(&store(&app), &id)).await
}

/// Async + blocking pool: scanning transcript files across a scope must not stall the UI thread.
#[tauri::command]
pub async fn session_search(app: AppHandle, scope: Scope, query: String) -> Result<Vec<agent::search::SessionSearchHit>> {
    blocking(move || Ok(agent::search::search(&store(&app), &scope, &query))).await
}

#[tauri::command]
pub async fn session_send(app: AppHandle, id: String, text: String, attachments: Option<Vec<agent::attach::Attachment>>) -> Result<()> {
    agent::send(app, id, text, attachments.unwrap_or_default()).await
}

/// Save pasted/dropped data (base64) as an attachment of a session.
#[tauri::command]
pub async fn attachment_save(app: AppHandle, session_id: String, name: String, mime: String, data: String) -> Result<agent::attach::Attachment> {
    blocking(move || {
        let st = store(&app);
        if !st.read(|d| d.sessions.iter().any(|s| s.id == session_id)) {
            return Err("会话不存在".into());
        }
        agent::attach::save(&st.attachments_dir(&session_id), &name, &mime, &data)
    })
    .await
}

#[tauri::command]
pub async fn attachment_info(paths: Vec<String>) -> Result<Vec<agent::attach::Attachment>> {
    blocking(move || agent::attach::info(&paths)).await
}

#[tauri::command]
pub async fn attachment_preview(path: String) -> Result<String> {
    blocking(move || agent::attach::preview(&path)).await
}

#[tauri::command]
pub async fn skill_list(app: AppHandle, session_id: String) -> Result<Vec<agent::skills::Skill>> {
    blocking(move || agent::session_skills(&store(&app), &session_id)).await
}

#[tauri::command]
pub fn session_stop(agents: State<'_, Arc<Agents>>, id: String) -> bool {
    agent::stop(&agents, &id)
}

#[tauri::command]
pub async fn session_answer(app: AppHandle, id: String, request_id: String, answers: agent::item::Answers) -> Result<()> {
    agent::answer(app, id, request_id, answers).await
}

#[tauri::command]
pub fn session_delete(store: S<'_>, agents: State<'_, Arc<Agents>>, id: String) -> Result<()> {
    agent::delete(&store, &agents, &id)
}

#[tauri::command]
pub fn session_patch(store: S<'_>, id: String, title: Option<String>, model: Option<String>, effort: Option<String>, fast: Option<bool>, access: Option<String>) -> Result<SessionMeta> {
    agent::patch(&store, &id, title, model, effort, fast, access)
}

#[tauri::command]
pub fn session_add_extra_scopes(app: AppHandle, store: S<'_>, agents: State<'_, Arc<Agents>>, id: String, scopes: Vec<Scope>) -> Result<SessionMeta> {
    let meta = agent::add_extra_scopes(&store, &agents, &id, scopes)?;
    let _ = app.emit("session-meta", &meta);
    Ok(meta)
}

#[tauri::command]
pub async fn agent_efforts(app: AppHandle, agent: String, model: Option<String>, refresh: Option<bool>) -> agent::effort::EffortList {
    let bin = store(&app).read(|d| d.settings.bin_of(&agent));
    tauri::async_runtime::spawn_blocking(move || agent::effort::levels(&agent, &bin, model.as_deref().unwrap_or(""), refresh.unwrap_or(false)))
        .await
        .unwrap_or_default()
}

#[tauri::command]
pub async fn agent_default_model(agent: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || agent::default_model(&agent)).await.ok().flatten()
}

#[tauri::command]
pub async fn agent_models(app: AppHandle, agent: String, refresh: Option<bool>) -> agent::models::ModelList {
    let bin = store(&app).read(|d| d.settings.bin_of(&agent));
    tauri::async_runtime::spawn_blocking(move || agent::models::list(&agent, &bin, refresh.unwrap_or(false)))
        .await
        .unwrap_or_default()
}

#[tauri::command]
pub fn session_mark_read(store: S<'_>, id: String) -> Result<SessionMeta> {
    agent::mark_read(&store, &id)
}

#[tauri::command]
pub fn session_clear_files(store: S<'_>, id: String) -> Result<SessionMeta> {
    agent::clear_files(&store, &id)
}

// ---------- AI commit messages ----------

/// `agent`/`model`: override the ones in Settings for this call.
/// `files`: describe only these paths (all changes when absent).
#[tauri::command]
pub async fn commit_message_generate(
    app: AppHandle,
    task_id: String,
    path: String,
    agent: Option<String>,
    model: Option<String>,
    files: Option<Vec<String>>,
) -> Result<String> {
    let (agent, bin, model, prompt) = store(&app).read(|d| {
        let s = &d.settings;
        let agent = agent
            .filter(|a| agent::is_valid_agent(a))
            .or_else(|| Some(s.commit_agent.clone()).filter(|a| agent::is_valid_agent(a)))
            .unwrap_or_else(|| if agent::is_valid_agent(&s.default_agent) { s.default_agent.clone() } else { "claude".into() });
        let bin = s.bin_of(&agent);
        (agent, bin, model.unwrap_or_else(|| s.commit_model.clone()), s.commit_prompt.clone())
    });
    agent::commitmsg::generate(agent::commitmsg::GenerateInput {
        task_id,
        repo: path,
        agent: &agent,
        bin: &bin,
        model: Some(model),
        system_prompt: &prompt,
        files,
    })
    .await
}

#[tauri::command]
pub fn commit_message_cancel(task_id: String) -> bool {
    agent::oneshot::cancel(&task_id)
}

#[tauri::command]
pub fn commit_message_default_prompt() -> &'static str {
    agent::commitmsg::DEFAULT_PROMPT
}

// ---------- integrated terminals ----------

#[tauri::command]
pub fn term_open(
    app: AppHandle,
    id: String,
    cwd: String,
    run: Option<String>,
    cols: u16,
    rows: u16,
    on_event: tauri::ipc::Channel<terminal::TermEvent>,
) -> Result<()> {
    let shell = store(&app).read(|d| d.settings.terminal_shell.clone());
    let terms = app.state::<Arc<terminal::Terminals>>();
    terminal::open(&terms, id, &cwd, &shell, run.as_deref(), cols, rows, on_event)
}

/// Stop a run terminal (Ctrl+C, then kill its process tree); resolves once it has exited.
#[tauri::command]
pub async fn term_stop(app: AppHandle, id: String) -> Result<bool> {
    let terms = app.state::<Arc<terminal::Terminals>>().inner().clone();
    blocking(move || Ok(terms.stop(&id))).await
}

#[tauri::command]
pub fn term_write(terms: State<'_, Arc<terminal::Terminals>>, id: String, data: String) -> Result<()> {
    terms.write(&id, &data)
}

#[tauri::command]
pub fn term_resize(terms: State<'_, Arc<terminal::Terminals>>, id: String, cols: u16, rows: u16) -> Result<()> {
    terms.resize(&id, cols, rows)
}

#[tauri::command]
pub fn term_close(terms: State<'_, Arc<terminal::Terminals>>, id: String) {
    terms.close(&id);
}

// ---------- files ----------
//
// `root` is a folder, `orion-ws:<id>` for a workspace, or `orion-wt:<path>` for a
// worktree combining 2+ working directories: its tree shows each mounted folder
// as a top-level folder, wherever it really is on disk.

fn virtual_mounts(store: &Store, root: &str) -> Option<Vec<(String, String)>> {
    workspace::mounts(store, root).or_else(|| worktrees::mounts(store, root))
}

/// (folder, path in it, prefix turning paths in it back into tree paths).
fn locate(app: &AppHandle, root: &str, rel: &str) -> Result<(String, String, String)> {
    match virtual_mounts(&store(app), root) {
        Some(m) => files::locate(&m, rel),
        None => Ok((root.to_string(), rel.to_string(), String::new())),
    }
}

#[tauri::command]
pub async fn fs_list_dir(app: AppHandle, root: String, rel: String) -> Result<Vec<files::Entry>> {
    blocking(move || {
        if let Some(m) = virtual_mounts(&store(&app), &root).filter(|_| rel.trim_matches(['/', '\\']).is_empty()) {
            return Ok(files::list_mounts(&m));
        }
        let (root, rel, _) = locate(&app, &root, &rel)?;
        files::list_dir(&root, &rel)
    })
    .await
}

#[tauri::command]
pub async fn fs_read_file(app: AppHandle, root: String, rel: String) -> Result<files::FileContent> {
    blocking(move || {
        let (root, rel, _) = locate(&app, &root, &rel)?;
        files::read(&root, &rel)
    })
    .await
}

#[tauri::command]
pub async fn fs_write_file(app: AppHandle, root: String, rel: String, text: String, encoding: String, expected_mtime: Option<u64>, force: bool) -> Result<u64> {
    blocking(move || {
        let (root, rel, _) = locate(&app, &root, &rel)?;
        let _lease = crate::activity::Lease::take([&root])?;
        files::write(&root, &rel, &text, &encoding, expected_mtime, force)
    })
    .await
}

#[tauri::command]
pub async fn fs_stat(app: AppHandle, root: String, rels: Vec<String>) -> Result<Vec<Option<u64>>> {
    blocking(move || {
        Ok(rels
            .iter()
            .map(|r| locate(&app, &root, r).ok().and_then(|(root, rel, _)| files::stat(&root, &[rel]).pop().flatten()))
            .collect())
    })
    .await
}

#[tauri::command]
pub async fn fs_create(app: AppHandle, root: String, rel: String, dir: bool) -> Result<String> {
    blocking(move || {
        let (root, rel, prefix) = locate(&app, &root, &rel)?;
        let _lease = crate::activity::Lease::take([&root])?;
        Ok(format!("{prefix}{}", files::create(&root, &rel, dir)?))
    })
    .await
}

#[tauri::command]
pub async fn fs_rename(app: AppHandle, root: String, from: String, to: String) -> Result<String> {
    blocking(move || {
        let (src_root, from, prefix) = locate(&app, &root, &from)?;
        let (dst_root, to, _) = locate(&app, &root, &to)?;
        if src_root != dst_root {
            crate::bail!("不能在不同的工作目录之间移动文件");
        }
        let _lease = crate::activity::Lease::take([&src_root])?;
        Ok(format!("{prefix}{}", files::rename(&src_root, &from, &to)?))
    })
    .await
}

#[tauri::command]
pub async fn fs_delete(app: AppHandle, root: String, rel: String) -> Result<()> {
    blocking(move || {
        let (root, rel, _) = locate(&app, &root, &rel)?;
        let _lease = crate::activity::Lease::take([&root])?;
        files::delete(&root, &rel)
    })
    .await
}

#[tauri::command]
pub async fn fs_index(app: AppHandle, root: String) -> Result<Vec<String>> {
    blocking(move || match virtual_mounts(&store(&app), &root) {
        Some(m) => Ok(files::index_mounts(&m)),
        None => files::index(&root),
    })
    .await
}
