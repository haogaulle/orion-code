//! AI agent sessions backed by local CLIs (Claude Code, Codex, Antigravity).
//! Each user turn spawns one CLI process that resumes the agent's own session
//! and talks to it over stdin/stdout until the turn ends, so the agent can stop
//! mid-turn to ask the user a question and carry on with the answer.

pub mod antigravity;
pub mod attach;
pub mod claude;
pub mod codex;
pub mod commitmsg;
pub mod effort;
pub mod item;
pub mod models;
pub mod oneshot;
pub mod resume;
pub mod runcmd;
pub mod search;
pub mod skills;

pub fn is_valid_agent(agent: &str) -> bool {
    matches!(agent, "claude" | "codex" | "antigravity")
}

use crate::bail;
use crate::error::Result;
use crate::store::{now_ms, new_id, Scope, SessionMeta, Store, TouchedFile};
use attach::Attachment;
pub use effort::{valid_effort, DEFAULT_EFFORT};
use item::{Answers, Item, Out, Parser};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[derive(Default)]
pub struct Agents {
    running: Mutex<HashMap<String, Running>>,
    starting: Mutex<std::collections::HashSet<String>>,
}

/// A turn in progress: how to stop it and how to hand it answers.
struct Running {
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    turn: String,
    pending: std::collections::HashSet<String>,
    answers: tokio::sync::mpsc::UnboundedSender<(String, Answers)>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ItemEvent<'a> {
    session_id: &'a str,
    item: &'a Item,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CreateSession {
    pub scope: Scope,
    pub agent: String,
    pub title: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub fast: Option<bool>,
    pub access: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetail {
    pub meta: SessionMeta,
    pub items: Vec<serde_json::Value>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    pub agent: String,
    pub path: Option<String>,
    pub version: Option<String>,
}

pub fn scope_cwd(store: &Store, scope: &Scope) -> Result<String> {
    if let Scope::Worktree(path) = scope {
        if !Path::new(path).is_dir() {
            bail!("工作树目录不存在: {path}");
        }
        let eff = crate::worktrees::primary_effective_path(store, path);
        if !Path::new(&eff).is_dir() {
            bail!("工作树的主工作目录不存在: {eff}，请调整工作目录顺序、修改工作目录或恢复为工作树根目录");
        }
        return Ok(eff);
    }
    store
        .read(|d| match scope {
            Scope::Repo(id) => d.repos.iter().find(|r| &r.id == id).map(|r| r.path.clone()),
            Scope::Workspace(id) => d.workspaces.iter().find(|w| &w.id == id).map(|w| w.path.clone()),
            Scope::Worktree(_) => None,
        })
        .ok_or_else(|| "仓库或工作区不存在".into())
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionTarget {
    /// Repo / worktree display name (used in git changes group headers).
    pub name: String,
    /// Relative working subdirectory inside `git_path`, if narrowed.
    pub work_label: Option<String>,
    /// Effective working directory (for agent `--add-dir` / `writableRoots`, prompts, and skills).
    pub work_path: String,
    /// Git working tree root (for `git status`, `git diff`, `git op`, and file-change snapshots).
    pub git_path: String,
    /// True when this working tree comes from `SessionMeta.extra_scopes` rather than `SessionMeta.scope`.
    pub extra: bool,
}

/// Every working tree inside a scope, with both its effective working directory and git root.
pub fn scope_targets(store: &Store, scope: &Scope) -> Vec<SessionTarget> {
    store.read(|d| match scope {
        Scope::Repo(id) => d
            .repos
            .iter()
            .filter(|r| &r.id == id)
            .map(|r| SessionTarget { name: r.name.clone(), work_label: None, work_path: r.path.clone(), git_path: r.path.clone(), extra: false })
            .collect(),
        Scope::Workspace(id) => d
            .workspaces
            .iter()
            .filter(|w| &w.id == id)
            .flat_map(|w| {
                crate::workspace::mount_entries(w).into_iter().map(|m| SessionTarget {
                    name: m.item_name,
                    work_label: m.work_dir,
                    work_path: m.path,
                    git_path: m.git_path,
                    extra: false,
                })
            })
            .collect(),
        Scope::Worktree(path) => {
            let norm = crate::proc::norm(path);
            let name = Path::new(&norm).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| norm.clone());
            let dirs = d.worktree_work_dirs(&norm);
            if dirs.is_empty() {
                vec![SessionTarget { name, work_label: None, work_path: norm.clone(), git_path: norm, extra: false }]
            } else {
                dirs.into_iter()
                    .map(|rel| SessionTarget {
                        name: name.clone(),
                        work_path: crate::worktrees::join_work_dir(&norm, Some(&rel)),
                        work_label: Some(rel),
                        git_path: norm.clone(),
                        extra: false,
                    })
                    .collect()
            }
        }
    })
}

pub fn same_scope(a: &Scope, b: &Scope) -> bool {
    match (a, b) {
        (Scope::Repo(x), Scope::Repo(y)) | (Scope::Workspace(x), Scope::Workspace(y)) => x == y,
        (Scope::Worktree(x), Scope::Worktree(y)) => crate::worktrees::same_path(x, y),
        _ => false,
    }
}

/// Every git working tree a session covers: primary scope targets first, followed by
/// deduplicated targets resolved from `meta.extra_scopes`.
pub fn session_targets(store: &Store, meta: &SessionMeta) -> Vec<SessionTarget> {
    let mut out: Vec<SessionTarget> = Vec::new();
    let mut push = |mut target: SessionTarget, extra: bool| {
        target.extra = extra;
        if !out.iter().any(|t| crate::worktrees::same_path(&t.git_path, &target.git_path) && crate::worktrees::same_path(&t.work_path, &target.work_path)) {
            out.push(target);
        }
    };
    for t in scope_targets(store, &meta.scope) {
        push(t, false);
    }
    for extra in &meta.extra_scopes {
        for t in scope_targets(store, extra) {
            push(t, true);
        }
    }
    out
}

/// Context block appended to the prompt when a worktree combines multiple working directories
/// inside the same repository so the agent knows the exact absolute paths alongside `cwd`.
fn combined_work_dirs_prompt_block(primary_cwd: &str, git_path: &str, peers: &[(Option<String>, String)]) -> String {
    if peers.is_empty() {
        return String::new();
    }
    let branch_note = crate::git::current_branch(Path::new(git_path))
        .map(|b| format!(" (branch: {b})"))
        .unwrap_or_default();
    let mut s = format!(
        "<combined_working_directories>\n\
         This worktree combines multiple working directories within the same git repository{branch_note}.\n\
         - Primary working directory (current cwd): {primary_cwd}\n\
         - Additional combined working directories (always use their absolute paths when reading, editing, searching, or running commands there):\n"
    );
    for (label, work_path) in peers {
        match label {
            Some(rel) => s.push_str(&format!("  - {rel}: {work_path}\n")),
            None => s.push_str(&format!("  - {work_path}\n")),
        }
    }
    s.push_str(
        "Search tools run from cwd only cover the primary working directory: explicitly pass the absolute paths above \
         when searching or editing across the combined directories, and check each directory's own CLAUDE.md / AGENTS.md before making changes there.\n\
         </combined_working_directories>",
    );
    s
}

/// Context block appended to the prompt so every agent knows the absolute paths and
/// branches of working directories attached to this session.
fn extra_dirs_prompt_block(dirs: &[(String, Option<String>, String, String)]) -> String {
    if dirs.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "<additional_working_directories>\n\
         The user attached the following additional working directories to this session (each is an independent git working tree or a designated working directory inside one; always use their absolute paths):\n",
    );
    for (name, work_label, work_path, git_path) in dirs {
        let label = match work_label {
            Some(rel) => format!("{name} [{rel}]"),
            None => name.clone(),
        };
        match crate::git::current_branch(Path::new(git_path)) {
            Some(branch) => s.push_str(&format!("- {label} (branch: {branch}): {work_path}\n")),
            None => s.push_str(&format!("- {label}: {work_path}\n")),
        }
    }
    s.push_str(
        "Run git, search, build, and test commands against the relevant path (e.g. `git -C <path> status`). \
         Check each directory's own CLAUDE.md / AGENTS.md before making changes there.\n\
         </additional_working_directories>",
    );
    s
}

type Fingerprint = HashMap<String, (String, Option<std::time::SystemTime>, u64)>;

/// Fingerprint of every changed file (abs path -> status, mtime, size), used to
/// attribute edits made through shell commands to the session.
fn snapshot(targets: &[String]) -> Fingerprint {
    let mut out = HashMap::new();
    for t in targets {
        if let Ok(files) = crate::git::status::status(Path::new(t)) {
            for f in files {
                let meta = std::fs::metadata(&f.abs).ok();
                out.insert(f.abs, (f.status, meta.as_ref().and_then(|m| m.modified().ok()), meta.map(|m| m.len()).unwrap_or(0)));
            }
        }
    }
    out
}

fn snapshot_diff(before: &Fingerprint, after: &Fingerprint) -> Vec<(String, String)> {
    let kind = |status: &str| match status {
        "added" | "untracked" => "write",
        "deleted" => "delete",
        _ => "edit",
    };
    let mut out: Vec<(String, String)> = after
        .iter()
        .filter(|(p, fp)| before.get(*p) != Some(*fp))
        .map(|(p, fp)| (p.clone(), kind(&fp.0).to_string()))
        .collect();
    // Changes that disappeared during the turn (committed or reverted by the agent).
    out.extend(before.keys().filter(|p| !after.contains_key(*p)).map(|p| (p.clone(), "edit".to_string())));
    out.sort();
    out
}

pub fn create(store: &Store, input: CreateSession) -> Result<SessionMeta> {
    if !is_valid_agent(&input.agent) {
        bail!("不支持的 Agent: {}", input.agent);
    }
    let cwd = scope_cwd(store, &input.scope)?;
    // Worktree scopes are keyed by worktree root path (not the subdir cwd).
    let scope = match input.scope {
        Scope::Worktree(p) => Scope::Worktree(crate::proc::norm(&p)),
        s => s,
    };
    let now = now_ms();
    let (default_model, default_effort) = store.read(|d| d.settings.session_defaults(&input.agent));
    let model = input.model.or(Some(default_model)).filter(|m| !m.trim().is_empty()).map(|m| m.trim().to_string());
    let effort = input.effort.and_then(|e| valid_effort(&e)).unwrap_or(default_effort);
    let fast = input.fast.unwrap_or_else(|| store.read(|d| d.settings.default_fast(&input.agent)));
    let meta = SessionMeta {
        id: new_id(),
        title: input.title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "新会话".into()),
        agent: input.agent,
        scope,
        cwd,
        agent_session_id: None,
        model,
        active_model: None,
        effort: Some(effort),
        fast: Some(fast),
        fast_state: None,
        access: input.access.unwrap_or_else(|| store.read(|d| d.settings.default_access.clone())),
        created_at: now,
        updated_at: now,
        status: "idle".into(),
        files: vec![],
        turns: 0,
        cost_usd: 0.0,
        input_tokens: 0,
        output_tokens: 0,
        unread: false,
        waiting: false,
        extra_scopes: vec![],
    };
    store.write(|d| {
        d.sessions.push(meta.clone());
        Ok(())
    })?;
    Ok(meta)
}

fn update_meta(store: &Store, id: &str, f: impl FnOnce(&mut SessionMeta)) -> Result<SessionMeta> {
    store.write(|d| {
        let m = d.sessions.iter_mut().find(|s| s.id == id).ok_or("会话不存在")?;
        f(m);
        Ok(m.clone())
    })
}

fn emit_item(app: &AppHandle, store: &Store, session_id: &str, item: &Item) {
    if let Ok(v) = serde_json::to_value(item) {
        if let Err(e) = store.append_transcript(session_id, &v) {
            log::error!("transcript write failed: {e}");
        }
    }
    let _ = app.emit("session-item", ItemEvent { session_id, item });
}

fn emit_meta(app: &AppHandle, meta: &SessionMeta) {
    let _ = app.emit("session-meta", meta);
}

/// What a turn hands the CLI besides the prompt text.
#[derive(Default)]
struct TurnExtras {
    /// Folders outside the working directory the agent should be allowed to read.
    read_dirs: Vec<String>,
    /// Members of a workspace: the agent works across them as if they were
    /// part of its working directory.
    work_dirs: Vec<String>,
    /// Images passed natively (Codex `localImage`, Antigravity ACP `image`).
    images: Vec<String>,
}

fn build_command(meta: &SessionMeta, bin: &str, extras: &TurnExtras) -> tokio::process::Command {
    let mut cmd = crate::proc::tokio_command(bin);
    cmd.current_dir(&meta.cwd);
    // Avoid nested-session detection if the app itself was launched from an agent.
    cmd.env_remove("CLAUDECODE").env_remove("CLAUDE_CODE_ENTRYPOINT");
    let model = meta.model.as_deref().filter(|m| !m.is_empty());
    let effort = meta.effort.as_deref().and_then(valid_effort);
    match meta.agent.as_str() {
        "claude" => {
            let mode = match meta.access.as_str() {
                "readonly" => "plan",
                "full" => "bypassPermissions",
                _ => "acceptEdits",
            };
            cmd.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--permission-mode", mode]);
            // Permission checks (AskUserQuestion among them) come to us as control requests.
            cmd.args(["--permission-prompt-tool", "stdio"]);
            for d in extras.work_dirs.iter().chain(&extras.read_dirs) {
                cmd.arg("--add-dir").arg(d);
            }
            if !extras.work_dirs.is_empty() {
                // Load each member's own CLAUDE.md too, as if Claude Code were started there.
                cmd.env("CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD", "1");
            }
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
            if let Some(e) = &effort {
                cmd.args(["--effort", e]);
            }
            if let Some(f) = meta.fast {
                // What `--fast-mode on|off` does on CLIs new enough to have it: a
                // flag-level `fastMode` setting, above the one in settings.json.
                cmd.arg("--settings").arg(format!("{{\"fastMode\":{f}}}"));
            }
            if let Some(id) = &meta.agent_session_id {
                cmd.args(["--resume", id]);
            }
        }
        "antigravity" => {
            cmd.arg("acp");
            cmd.env(antigravity::DISABLE_AUTO_UPDATE_ENV.0, antigravity::DISABLE_AUTO_UPDATE_ENV.1);
            for d in extras.work_dirs.iter().chain(&extras.read_dirs) {
                cmd.arg("--add-dir").arg(d);
            }
            if meta.access == "full" {
                cmd.arg("--dangerously-skip-permissions");
            } else {
                cmd.arg("--sandbox");
            }
        }
        _ => {
            for f in codex::FEATURES {
                cmd.arg("-c").arg(format!("features.{f}=true"));
            }
            cmd.arg("app-server");
        }
    }
    cmd
}

/// What an Antigravity turn tells its ACP server.
fn antigravity_turn(meta: &SessionMeta, prompt: String, extras: &TurnExtras) -> antigravity::AntigravityTurn {
    antigravity::AntigravityTurn {
        cwd: meta.cwd.clone(),
        prompt,
        images: extras.images.clone(),
        session_id: meta.agent_session_id.clone(),
        model: meta.model.clone().filter(|m| !m.is_empty()),
        effort: meta.effort.as_deref().and_then(valid_effort),
        fast: meta.fast,
        access: meta.access.clone(),
        work_dirs: extras.work_dirs.clone(),
        read_dirs: extras.read_dirs.clone(),
    }
}

/// What a Codex turn tells its app-server.
fn codex_turn(meta: &SessionMeta, prompt: String, extras: &TurnExtras) -> codex::CodexTurn {
    let sandbox = match meta.access.as_str() {
        "readonly" => "read-only",
        "full" => "danger-full-access",
        _ => "workspace-write",
    };
    codex::CodexTurn {
        cwd: meta.cwd.clone(),
        prompt,
        images: extras.images.clone(),
        thread_id: meta.agent_session_id.clone(),
        model: meta.model.clone().filter(|m| !m.is_empty()),
        effort: meta.effort.as_deref().and_then(valid_effort).map(|e| e.to_string()),
        service_tier: codex_service_tier(meta.fast, codex_config_value("service_tier").is_some()).map(String::from),
        sandbox: sandbox.into(),
        // Workspace members are writable alongside the working directory
        // (read-only and full access reach them anyway).
        writable_roots: if sandbox == "workspace-write" { extras.work_dirs.clone() } else { vec![] },
    }
}

/// The `service_tier` a Codex turn is given. `fast` (Codex's own name for its
/// Fast mode, the `priority` tier; newer CLIs take the catalog id too) turns it
/// on; off is the standard tier, said out loud only when `config.toml` picks a
/// tier itself, since CLIs before tier ids know no `default`.
fn codex_service_tier(fast: Option<bool>, config_sets_tier: bool) -> Option<&'static str> {
    match fast {
        Some(true) => Some("fast"),
        Some(false) if config_sets_tier => Some("default"),
        _ => None,
    }
}

/// Skills and prompt commands visible to a session.
pub fn session_skills(store: &Store, session_id: &str) -> Result<Vec<skills::Skill>> {
    let meta = store.read(|d| d.sessions.iter().find(|s| s.id == session_id).cloned()).ok_or("会话不存在")?;
    Ok(scope_skills(store, &meta))
}

fn scope_skills(store: &Store, meta: &SessionMeta) -> Vec<skills::Skill> {
    let mut bases = vec![meta.cwd.clone()];
    bases.extend(session_targets(store, meta).into_iter().map(|t| t.work_path));
    let extra = store.read(|d| d.settings.skill_dirs.clone());
    skills::list(&bases, &extra)
}

use crate::proc::inside;

pub async fn send(app: AppHandle, session_id: String, text: String, attachments: Vec<Attachment>) -> Result<()> {
    dispatch(app, session_id, text, attachments, None).await
}

pub(crate) async fn send_managed(app: AppHandle, expected: &SessionMeta, text: String) -> Result<()> {
    dispatch(app, expected.id.clone(), text, vec![], Some(expected)).await
}

// Reserve before any await, including skill discovery and filesystem snapshots.
struct Reservation<'a>(&'a Agents, &'a str);
impl Drop for Reservation<'_> {
    fn drop(&mut self) { self.0.starting.lock().remove(self.1); }
}

async fn dispatch(app: AppHandle, session_id: String, text: String, attachments: Vec<Attachment>, expected: Option<&SessionMeta>) -> Result<()> {
    let managed = expected.is_some();
    let store = app.state::<Store>();
    let agents = app.state::<Arc<Agents>>();
    if !agents.starting.lock().insert(session_id.clone()) {
        bail!("会话正在启动");
    }
    let reservation = Reservation(&agents, &session_id);
    if text.trim().is_empty() && attachments.is_empty() {
        bail!("消息不能为空");
    }
    for a in &attachments {
        if !Path::new(&a.path).is_file() {
            bail!("附件不存在: {}", a.path);
        }
    }
    if agents.running.lock().contains_key(&session_id) {
        bail!("会话正在运行中");
    }
    let meta = store.read(|d| d.sessions.iter().find(|s| s.id == session_id).cloned()).ok_or("会话不存在")?;
    if let Some(initial) = expected {
        if !matches!(initial.access.as_str(), "readonly" | "edit") || meta.access != initial.access
            || meta.model != initial.model || meta.scope != initial.scope || !meta.extra_scopes.is_empty() || meta.agent_session_id.is_some()
        {
            bail!("主 Bot 会话配置已变化，请重新分派");
        }
    }
    // Sessions from before effort was tracked take the default from Settings.
    // Likewise fast mode.
    let meta = if meta.effort.is_some() && meta.fast.is_some() {
        meta
    } else {
        let (e, f) = store.read(|d| (d.settings.session_defaults(&meta.agent).1, d.settings.default_fast(&meta.agent)));
        let m = update_meta(&store, &session_id, |m| {
            m.effort.get_or_insert(e);
            m.fast.get_or_insert(f);
        })?;
        emit_meta(&app, &m);
        m
    };
    if !Path::new(&meta.cwd).is_dir() {
        bail!("工作目录不存在: {}", meta.cwd);
    }
    let bin = store.read(|d| d.settings.bin_of(&meta.agent));
    if crate::proc::resolve(&bin).is_none() {
        bail!("找不到 {} 命令行（{}），请先安装或在设置中指定路径", meta.agent, bin);
    }

    let all_targets = session_targets(&store, &meta);
    let write_lease = if meta.access == "readonly" { None } else {
        Some(crate::activity::Lease::take(all_targets.iter().map(|t| &t.git_path))?)
    };
    let mut extras = TurnExtras::default();
    let mut worktree_peer_dirs: Vec<(Option<String>, String)> = Vec::new();
    let mut extra_prompt_dirs: Vec<(String, Option<String>, String, String)> = Vec::new();
    let mut missing_work_dirs: Vec<String> = Vec::new();
    let mut missing_extra_dirs: Vec<String> = Vec::new();
    for t in &all_targets {
        if !t.extra && !matches!(meta.scope, Scope::Workspace(_) | Scope::Worktree(_)) {
            continue;
        }
        if crate::proc::same_dir(&t.work_path, &meta.cwd) {
            continue;
        }
        if Path::new(&t.work_path).is_dir() {
            if !extras.work_dirs.iter().any(|d| crate::proc::same_dir(d, &t.work_path)) {
                extras.work_dirs.push(t.work_path.clone());
            }
            if t.extra {
                extra_prompt_dirs.push((t.name.clone(), t.work_label.clone(), t.work_path.clone(), t.git_path.clone()));
            } else if matches!(meta.scope, Scope::Worktree(_)) {
                worktree_peer_dirs.push((t.work_label.clone(), t.work_path.clone()));
            }
        } else {
            let desc = match &t.work_label {
                Some(rel) => format!("{} [{}] ({})", t.name, rel, t.work_path),
                None => format!("{} ({})", t.name, t.work_path),
            };
            if t.extra {
                missing_extra_dirs.push(desc);
            } else if matches!(meta.scope, Scope::Worktree(_)) {
                missing_work_dirs.push(desc);
            }
        }
    }
    // A leading `/name` invokes a skill or prompt command.
    let mut prompt = text.trim().to_string();
    if !managed && prompt.starts_with('/') {
        let m = meta.clone();
        let st = app.clone();
        let found = tauri::async_runtime::spawn_blocking(move || scope_skills(&st.state::<Store>(), &m)).await.unwrap_or_default();
        if let Some((expanded, skill)) = skills::expand(&prompt, &found) {
            prompt = expanded;
            if !inside(&skill.dir, &meta.cwd) && !extras.work_dirs.iter().any(|d| inside(&skill.dir, d)) {
                extras.read_dirs.push(skill.dir.clone());
            }
        }
    }
    if !attachments.is_empty() {
        let block = attach::prompt_block(&attachments, &meta.agent);
        prompt = if prompt.is_empty() { format!("Please look at the attached files.\n\n{block}") } else { format!("{prompt}\n\n{block}") };
        for a in &attachments {
            let dir = Path::new(&a.path).parent().map(crate::proc::norm).unwrap_or_default();
            if !dir.is_empty() && !inside(&dir, &meta.cwd) && !extras.read_dirs.contains(&dir) && !extras.work_dirs.iter().any(|d| inside(&dir, d)) {
                extras.read_dirs.push(dir);
            }
            if a.is_image() {
                extras.images.push(a.path.clone());
            }
        }
    }
    if !worktree_peer_dirs.is_empty() {
        let primary_cwd = meta.cwd.clone();
        let git_path = match &meta.scope {
            Scope::Worktree(p) => p.clone(),
            _ => primary_cwd.clone(),
        };
        let peers = worktree_peer_dirs;
        let block = tauri::async_runtime::spawn_blocking(move || combined_work_dirs_prompt_block(&primary_cwd, &git_path, &peers))
            .await
            .unwrap_or_default();
        if !block.is_empty() {
            prompt = if prompt.is_empty() { block } else { format!("{prompt}\n\n{block}") };
        }
    }
    if !extra_prompt_dirs.is_empty() {
        let dirs = extra_prompt_dirs;
        let block = tauri::async_runtime::spawn_blocking(move || extra_dirs_prompt_block(&dirs)).await.unwrap_or_default();
        if !block.is_empty() {
            prompt = if prompt.is_empty() { block } else { format!("{prompt}\n\n{block}") };
        }
    }

    // A moved worktree gives its sessions a new cwd; Claude looks up transcripts by cwd.
    if meta.agent == "claude" {
        if let (Some(id), Some(projects)) = (meta.agent_session_id.clone(), resume::claude_projects_dir()) {
            let cwd = meta.cwd.clone();
            let r = tauri::async_runtime::spawn_blocking(move || resume::prepare(&projects, &cwd, &id)).await.unwrap_or(resume::Resume::Ready);
            if r == resume::Resume::Missing {
                let m = update_meta(&store, &session_id, |m| m.agent_session_id = None)?;
                emit_meta(&app, &m);
                emit_item(&app, &store, &session_id, &Item::notice("warn", "找不到 Claude Code 中这个会话的记录，已开始新的 Agent 会话：上方的对话仍然保留，但 Agent 不记得之前的上下文"));
            }
        }
    }

    let user_item = Item { attachments: attachments.clone(), ..Item::text(new_id(), "user", text.trim().to_string()) };
    emit_item(&app, &store, &session_id, &user_item);
    if !missing_work_dirs.is_empty() {
        emit_item(
            &app,
            &store,
            &session_id,
            &Item::notice("warn", format!("以下已配置的工作目录不存在，本轮已跳过：\n{}", missing_work_dirs.join("\n"))),
        );
    }
    if !missing_extra_dirs.is_empty() {
        emit_item(
            &app,
            &store,
            &session_id,
            &Item::notice("warn", format!("以下附加工作目录不存在，本轮已跳过：\n{}", missing_extra_dirs.join("\n"))),
        );
    }
    let meta = update_meta(&store, &session_id, |m| {
        m.status = "running".into();
        m.unread = false;
        m.updated_at = now_ms();
        if m.title == "新会话" {
            let first = text.trim().lines().next().unwrap_or("").to_string();
            let first = if first.is_empty() { attachments.first().map(|a| a.name.clone()).unwrap_or_default() } else { first };
            let t: String = first.chars().take(40).collect();
            if !t.is_empty() {
                m.title = t;
            }
        }
    })?;
    emit_meta(&app, &meta);

    if (write_lease.is_none() && meta.access != "readonly") || session_targets(&store, &meta) != all_targets {
        let m = update_meta(&store, &session_id, |m| m.status = "error".into())?;
        emit_meta(&app, &m);
        bail!("工作范围或写入权限已变化，请重新发送");
    }
    let mut targets: Vec<String> = Vec::new();
    for t in all_targets {
        if Path::new(&t.git_path).is_dir() && !targets.iter().any(|p| crate::worktrees::same_path(p, &t.git_path)) {
            targets.push(t.git_path);
        }
    }
    let before = {
        let t = targets.clone();
        tauri::async_runtime::spawn_blocking(move || snapshot(&t)).await.unwrap_or_default()
    };
    if expected.is_some_and(|initial| !crate::bot::can_start(&app, initial)) {
        let m = update_meta(&store, &session_id, |m| m.status = "error".into())?;
        emit_meta(&app, &m);
        bail!("主 Bot 会话范围变化，已取消启动");
    }
    let mut cmd = build_command(&meta, &bin, &extras);
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    // Own process group, so stopping can kill what the CLI started too.
    #[cfg(unix)]
    cmd.process_group(0);
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            emit_item(&app, &store, &session_id, &Item::notice("error", format!("启动 {} 失败: {e}", meta.agent)));
            let m = update_meta(&store, &session_id, |m| m.status = "error".into())?;
            emit_meta(&app, &m);
            return Err(e.into());
        }
    };
    let (cancel, rx) = tokio::sync::oneshot::channel();
    let (answers, answers_rx) = tokio::sync::mpsc::unbounded_channel();
    let turn = uuid::Uuid::new_v4().to_string();
    agents.running.lock().insert(session_id.clone(), Running { cancel: Some(cancel), answers, turn: turn.clone(), pending: Default::default() });
    drop(reservation);
    crate::bot::record(&app, &session_id, &turn, "running", managed && meta.access == "readonly");
    let parser: Box<dyn Parser> = match meta.agent.as_str() {
        "claude" => Box::new(claude::ClaudeParser::new(meta.cwd.clone(), prompt)),
        "antigravity" => Box::new(antigravity::AntigravityParser::new(antigravity_turn(&meta, prompt, &extras))),
        _ => Box::new(codex::CodexParser::new(codex_turn(&meta, prompt, &extras))),
    };
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let _write_lease = write_lease;
        run_turn(app2, session_id, child, parser, Channels { cancel: rx, answers: answers_rx, turn }, targets, before).await;
    });
    Ok(())
}

/// What reaches a running turn from the UI.
struct Channels {
    turn: String,
    cancel: tokio::sync::oneshot::Receiver<()>,
    answers: tokio::sync::mpsc::UnboundedReceiver<(String, Answers)>,
}

/// How long a CLI may take to exit once its turn is over and stdin is closed.
const EXIT_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

async fn run_turn(
    app: AppHandle,
    session_id: String,
    mut child: tokio::process::Child,
    mut parser: Box<dyn Parser>,
    channels: Channels,
    targets: Vec<String>,
    before: Fingerprint,
) {
    let Channels { mut cancel, mut answers, turn } = channels;
    let store = app.state::<Store>();
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        let s = String::from_utf8_lossy(&buf).into_owned();
        let tail: String = s.chars().rev().take(4000).collect::<Vec<_>>().into_iter().rev().collect();
        tail
    });
    let mut lines = BufReader::new(stdout).lines();
    let mut cancelled = false;
    let mut resume_missing = false;
    let mut unsuccessful = false;
    // Lines for stdin, and whether to close it, as the parser asks.
    let mut to_send: Vec<String> = Vec::new();
    let mut close_input = false;
    let mut handle = |outs: Vec<Out>, to_send: &mut Vec<String>, close_input: &mut bool| {
        for o in outs {
            match o {
                Out::Send(line) => to_send.push(line),
                Out::CloseInput => *close_input = true,
                Out::ResumeMissing => resume_missing = true,
                Out::Waiting(w) => {
                    if let Ok(m) = update_meta(&store, &session_id, |m| m.waiting = w) {
                        emit_meta(&app, &m);
                    }
                }
                Out::Item(item) => {
                    if let Some(q) = &item.question {
                        if let Some(r) = app.state::<Arc<Agents>>().running.lock().get_mut(&session_id) {
                            if q.status == "pending" { r.pending.insert(q.request_id.clone()); }
                            else { r.pending.remove(&q.request_id); }
                        }
                        crate::bot::question(&app, &session_id, &turn, &item);
                    }
                    unsuccessful |= item.stats.as_ref().is_some_and(|s| !s.ok);
                    emit_item(&app, &store, &session_id, &item);
                }
                Out::SessionId(id) => {
                    if let Ok(m) = update_meta(&store, &session_id, |m| m.agent_session_id = Some(id)) {
                        emit_meta(&app, &m);
                    }
                }
                Out::Model(model) => {
                    if let Ok(m) = update_meta(&store, &session_id, |m| m.active_model = Some(model)) {
                        emit_meta(&app, &m);
                    }
                }
                Out::FastState(st) => {
                    if let Ok(m) = update_meta(&store, &session_id, |m| m.fast_state = Some(st)) {
                        emit_meta(&app, &m);
                    }
                }
                Out::Touch(files) => {
                    let now = now_ms();
                    if let Ok(m) = update_meta(&store, &session_id, |m| {
                        for (path, kind) in files {
                            match m.files.iter_mut().find(|f| f.path == path) {
                                Some(f) => {
                                    f.updated_at = now;
                                    if kind == "delete" || f.kind != "write" {
                                        f.kind = kind;
                                    }
                                }
                                None => m.files.push(TouchedFile { path, kind, updated_at: now }),
                            }
                        }
                    }) {
                        emit_meta(&app, &m);
                    }
                }
                Out::Stats(s) => {
                    unsuccessful |= !s.ok;
                    if let Ok(m) = update_meta(&store, &session_id, |m| {
                        m.cost_usd += s.cost_usd.unwrap_or(0.0);
                        m.input_tokens += s.input_tokens;
                        m.output_tokens += s.output_tokens;
                    }) {
                        emit_meta(&app, &m);
                    }
                }
            }
        }
    };
    handle(parser.start(), &mut to_send, &mut close_input);
    loop {
        if let Some(w) = stdin.as_mut() {
            for line in to_send.drain(..) {
                if w.write_all(format!("{line}\n").as_bytes()).await.is_err() || w.flush().await.is_err() {
                    break;
                }
            }
        }
        to_send.clear();
        if close_input {
            if let Some(mut w) = stdin.take() {
                let _ = w.shutdown().await;
            }
        }
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(l)) => {
                    let l = l.trim();
                    if !l.is_empty() {
                        handle(parser.feed(l), &mut to_send, &mut close_input);
                    }
                }
                _ => break,
            },
            Some((request_id, a)) = answers.recv() => {
                handle(parser.answer(&request_id, a), &mut to_send, &mut close_input);
            }
            // A CLI that keeps running after its turn is over is stopped.
            _ = tokio::time::sleep(EXIT_GRACE), if close_input && parser.completed() => {
                if let Some(pid) = child.id() {
                    crate::proc::kill_tree(pid);
                }
                let _ = child.start_kill();
                break;
            }
            _ = &mut cancel => {
                cancelled = true;
                handle(parser.cancel(), &mut to_send, &mut close_input);
                if let Some(mut w) = stdin.take() {
                    for line in to_send.drain(..) {
                        let _ = w.write_all(format!("{line}\n").as_bytes()).await;
                    }
                    let _ = w.flush().await;
                    let _ = w.shutdown().await;
                }
                // The CLI is often a wrapper (claude.cmd -> cmd.exe -> node on
                // Windows, an npm shim around codex): killing only the direct
                // child leaves the real agent running and holding the pipes.
                if let Some(pid) = child.id() {
                    crate::proc::kill_tree(pid);
                }
                let _ = child.start_kill();
                break;
            }
        }
    }
    let status = child.wait().await;
    // Once stopped, don't wait on a pipe that something detached may still hold.
    let stderr_tail = if cancelled {
        tokio::time::timeout(std::time::Duration::from_secs(2), stderr_task).await.ok().and_then(|r| r.ok()).unwrap_or_default()
    } else {
        stderr_task.await.unwrap_or_default()
    };
    drop(stdin);
    handle(parser.finish(cancelled), &mut to_send, &mut close_input);
    let after = tauri::async_runtime::spawn_blocking(move || snapshot(&targets)).await.unwrap_or_default();
    let touched = snapshot_diff(&before, &after);
    if !touched.is_empty() {
        handle(vec![Out::Touch(touched)], &mut to_send, &mut close_input);
    }
    let failed = !cancelled && (!parser.completed() || status.as_ref().map(|s| !s.success()).unwrap_or(true));
    if cancelled {
        emit_item(&app, &store, &session_id, &Item::notice("warn", "已停止"));
    } else if failed && !parser.completed() {
        let code = status.as_ref().ok().and_then(|s| s.code()).map(|c| c.to_string()).unwrap_or_else(|| "?".into());
        let msg = if stderr_tail.trim().is_empty() { format!("进程异常退出 (exit {code})") } else { format!("进程异常退出 (exit {code}):\n{}", stderr_tail.trim()) };
        emit_item(&app, &store, &session_id, &Item::notice("error", msg));
        if resume::is_missing_session_error(&stderr_tail) {
            resume_missing = true;
        }
    }
    if resume_missing && !cancelled {
        if let Ok(m) = update_meta(&store, &session_id, |m| m.agent_session_id = None) {
            emit_meta(&app, &m);
        }
        emit_item(&app, &store, &session_id, &Item::notice("warn", "Agent 端找不到要续接的会话，已重置。请重新发送这条消息，Agent 将从新会话开始（不记得之前的上下文）"));
    }
    if let Ok(m) = update_meta(&store, &session_id, |m| {
        m.status = if failed && !parser.completed() { "error" } else { "idle" }.into();
        m.waiting = false;
        m.turns += 1;
        // A turn the user stopped themselves needs no attention.
        m.unread = !cancelled;
        m.updated_at = now_ms();
    }) {
        emit_meta(&app, &m);
    }
    let result = if cancelled { "stopped" } else if failed || unsuccessful || resume_missing { "failed" } else { "done" };
    crate::bot::record(&app, &session_id, &turn, result, false);
    app.state::<Arc<Agents>>().running.lock().remove(&session_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_top_level_toml_model() {
        let t = "# c\nmodel = \"gpt-5-codex\"\n[profiles.x]\nmodel = \"o3\"\n";
        assert_eq!(toml_top_level_string(t, "model").as_deref(), Some("gpt-5-codex"));
        assert_eq!(toml_top_level_string("[a]\nmodel = \"x\"", "model"), None);
        assert_eq!(toml_top_level_string("model_provider = 'x'", "model"), None);
    }

    fn args(cmd: &tokio::process::Command) -> Vec<String> {
        cmd.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn workspace_members_are_added_dirs() {
        let mut meta = SessionMeta {
            id: "s".into(),
            title: String::new(),
            agent: "claude".into(),
            scope: Scope::Workspace("w".into()),
            cwd: "/ws".into(),
            agent_session_id: Some("abc".into()),
            model: None,
            active_model: None,
            effort: None,
            fast: None,
            fast_state: None,
            access: "edit".into(),
            created_at: 0,
            updated_at: 0,
            status: "idle".into(),
            files: vec![],
            turns: 0,
            cost_usd: 0.0,
            input_tokens: 0,
            output_tokens: 0,
            unread: false,
            waiting: false,
            extra_scopes: vec![],
        };
        let extras = TurnExtras { work_dirs: vec!["/a".into(), "/b".into()], read_dirs: vec!["/skill".into()], images: vec![] };
        let cmd = build_command(&meta, "claude", &extras);
        let a = args(&cmd);
        let dirs: Vec<_> = a.windows(2).filter(|w| w[0] == "--add-dir").map(|w| w[1].as_str()).collect();
        assert_eq!(dirs, vec!["/a", "/b", "/skill"]);
        assert!(a.windows(2).any(|w| w[0] == "--permission-prompt-tool" && w[1] == "stdio"));
        assert!(a.windows(2).any(|w| w[0] == "--input-format" && w[1] == "stream-json"));
        assert!(cmd.as_std().get_envs().any(|(k, v)| k == "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD" && v.is_some()));

        meta.agent = "codex".into();
        assert_eq!(args(&build_command(&meta, "codex", &extras)).last().map(String::as_str), Some("app-server"));
        let t = codex_turn(&meta, "p".into(), &extras);
        assert_eq!((t.sandbox.as_str(), t.writable_roots.clone(), t.thread_id.as_deref()), ("workspace-write", vec!["/a".to_string(), "/b".to_string()], Some("abc")));
        meta.access = "readonly".into();
        let t = codex_turn(&meta, "p".into(), &extras);
        assert_eq!((t.sandbox.as_str(), t.writable_roots.len()), ("read-only", 0));

        meta.agent = "antigravity".into();
        meta.access = "edit".into();
        let cmd = build_command(&meta, "agy", &extras);
        let a = args(&cmd);
        assert_eq!(a.first().map(String::as_str), Some("acp"));
        let dirs: Vec<_> = a.windows(2).filter(|w| w[0] == "--add-dir").map(|w| w[1].as_str()).collect();
        assert_eq!(dirs, vec!["/a", "/b", "/skill"]);
        assert!(a.iter().any(|x| x == "--sandbox"));
        assert!(!a.iter().any(|x| x == "--dangerously-skip-permissions"));
        meta.access = "full".into();
        let a = args(&build_command(&meta, "agy", &extras));
        assert!(a.iter().any(|x| x == "--dangerously-skip-permissions"));
        assert!(!a.iter().any(|x| x == "--sandbox"));
    }

    #[test]
    fn codex_fast_mode_tier() {
        assert_eq!(codex_service_tier(Some(true), false), Some("fast"));
        assert_eq!(codex_service_tier(Some(false), false), None);
        assert_eq!(codex_service_tier(Some(false), true), Some("default"));
        assert_eq!(codex_service_tier(None, true), None);
    }

    #[test]
    fn snapshot_diff_detects_new_changed_and_vanished() {
        let t = Some(std::time::SystemTime::UNIX_EPOCH);
        let mut before: Fingerprint = HashMap::new();
        before.insert("/r/a".into(), ("modified".into(), t, 1));
        before.insert("/r/b".into(), ("modified".into(), t, 1));
        before.insert("/r/gone".into(), ("modified".into(), t, 1));
        let mut after = before.clone();
        after.remove("/r/gone");
        after.insert("/r/b".into(), ("modified".into(), t, 2));
        after.insert("/r/new".into(), ("untracked".into(), t, 3));
        let d = snapshot_diff(&before, &after);
        assert_eq!(d, vec![
            ("/r/b".to_string(), "edit".to_string()),
            ("/r/gone".to_string(), "edit".to_string()),
            ("/r/new".to_string(), "write".to_string()),
        ]);
    }

    #[test]
    fn add_extra_scopes_appends_dedups_and_resolves_targets() {
        use crate::store::{Repo, Workspace, WorkspaceItem};

        let root = std::env::temp_dir().join(format!("orion-extra-{}", new_id()));
        let r1 = root.join("r1");
        let r2 = root.join("r2");
        let r3 = root.join("r3");
        let wt = root.join("r2-wt");
        for d in [&r1, &r2, &r3, &wt] {
            std::fs::create_dir_all(d).unwrap();
        }
        let store = Store::load(root.join("data")).unwrap();
        let agents = Agents::default();
        let p = |d: &std::path::Path| crate::proc::norm(d);
        store
            .write(|d| {
                d.repos.push(Repo { id: "r1".into(), name: "repo1".into(), path: p(&r1), origin_url: None, added_at: 0, run_configs: vec![] });
                d.repos.push(Repo { id: "r2".into(), name: "repo2".into(), path: p(&r2), origin_url: None, added_at: 0, run_configs: vec![] });
                d.repos.push(Repo { id: "r3".into(), name: "repo3".into(), path: p(&r3), origin_url: None, added_at: 0, run_configs: vec![] });
                d.workspaces.push(Workspace {
                    id: "w1".into(),
                    name: "ws1".into(),
                    path: p(&root.join("ws1")),
                    created_at: 0,
                    items: vec![
                        WorkspaceItem { repo_id: "r1".into(), name: "repo1".into(), path: p(&r1), branch: "main".into(), base: None, created_branch: false, created_worktree: false, work_dirs: vec![] },
                        WorkspaceItem { repo_id: "r3".into(), name: "repo3".into(), path: p(&r3), branch: "dev".into(), base: None, created_branch: false, created_worktree: false, work_dirs: vec![] },
                    ],
                });
                Ok(())
            })
            .unwrap();

        let s = create(&store, CreateSession { scope: Scope::Repo("r1".into()), agent: "claude".into(), title: None, model: None, effort: None, fast: None, access: None }).unwrap();
        // Adding primary scope itself, duplicates, and trailing slashes on worktree are normalized and deduplicated.
        let m = add_extra_scopes(
            &store,
            &agents,
            &s.id,
            vec![
                Scope::Repo("r1".into()),
                Scope::Repo("r2".into()),
                Scope::Repo("r2".into()),
                Scope::Worktree(format!("{}/", p(&wt))),
                Scope::Workspace("w1".into()),
            ],
        )
        .unwrap();
        assert_eq!(m.extra_scopes, vec![Scope::Repo("r2".into()), Scope::Worktree(p(&wt)), Scope::Workspace("w1".into())]);

        // Targets deduplicate r1 (already primary) while keeping r2, wt, and r3 (from ws1) as extra.
        let targets = session_targets(&store, &m);
        let summary: Vec<(&str, &str, bool)> = targets.iter().map(|t| (t.work_path.as_str(), t.git_path.as_str(), t.extra)).collect();
        let (p1, p2, pwt, p3) = (p(&r1), p(&r2), p(&wt), p(&r3));
        assert_eq!(summary, vec![
            (p1.as_str(), p1.as_str(), false),
            (p2.as_str(), p2.as_str(), true),
            (pwt.as_str(), pwt.as_str(), true),
            (p3.as_str(), p3.as_str(), true),
        ]);

        // Worktree with multiple custom work_dirs resolves every subdir as a target while preserving git_path at root.
        let wt_sub1 = wt.join("services/pay");
        let wt_sub2 = wt.join("packages/shared");
        std::fs::create_dir_all(&wt_sub1).unwrap();
        std::fs::create_dir_all(&wt_sub2).unwrap();
        store
            .write(|d| {
                d.set_worktree_work_dirs(&pwt, vec!["services/pay".into(), "packages/shared".into()]);
                Ok(())
            })
            .unwrap();
        let targets2 = session_targets(&store, &m);
        let wt_targets: Vec<(&str, &str, Option<&str>)> = targets2
            .iter()
            .filter(|t| t.git_path == pwt)
            .map(|t| (t.work_path.as_str(), t.git_path.as_str(), t.work_label.as_deref()))
            .collect();
        let (psub1, psub2) = (p(&wt_sub1), p(&wt_sub2));
        assert_eq!(wt_targets, vec![
            (psub1.as_str(), pwt.as_str(), Some("services/pay")),
            (psub2.as_str(), pwt.as_str(), Some("packages/shared")),
        ]);

        // Running session rejects adding extra scopes.
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let (atx, _arx) = tokio::sync::mpsc::unbounded_channel();
        agents.running.lock().insert(s.id.clone(), Running { cancel: Some(tx), answers: atx, turn: new_id(), pending: Default::default() });
        assert!(add_extra_scopes(&store, &agents, &s.id, vec![Scope::Repo("r3".into())]).is_err());
        agents.running.lock().remove(&s.id);

        // Prompt blocks list paths clearly.
        let block = extra_dirs_prompt_block(&[("repo2".into(), Some("services/pay".into()), p2.clone(), p2.clone())]);
        assert!(block.contains("<additional_working_directories>"));
        assert!(block.contains("repo2 [services/pay]"));
        assert!(block.contains(&p2));

        let combined = combined_work_dirs_prompt_block(&psub1, &pwt, &[(Some("packages/shared".into()), psub2.clone())]);
        assert!(combined.contains("<combined_working_directories>"));
        assert!(combined.contains(&psub1));
        assert!(combined.contains(&psub2));
        assert!(combined.contains("packages/shared"));

        let _ = std::fs::remove_dir_all(&root);
    }
}

pub fn stop(agents: &Agents, session_id: &str) -> bool {
    stop_turn(agents, session_id, None)
}

pub fn active_turn(agents: &Agents, sid: &str) -> Option<String> {
    agents.running.lock().get(sid).map(|r| r.turn.clone())
}

pub fn stop_turn(agents: &Agents, sid: &str, expected: Option<&str>) -> bool {
    agents.running.lock().get_mut(sid).filter(|r| expected.is_none_or(|t| t == r.turn))
        .and_then(|r| r.cancel.take()).is_some_and(|tx| tx.send(()).is_ok())
}

pub fn answer_turn(agents: &Agents, sid: &str, expected: Option<&str>, request: String, answers: Answers) -> Result<()> {
    let mut running = agents.running.lock();
    let r = running.get_mut(sid).ok_or("该轮次已结束")?;
    if expected.is_some_and(|t| t != r.turn) || r.cancel.is_none() || !r.pending.remove(&request) {
        bail!("问题已处理或过期");
    }
    r.answers.send((request, answers)).map_err(|_| "该轮次已结束".into())
}

/// Hands the user's answers to a question the agent asked: to the running
/// turn, or, for an async question whose turn is over, as the next message.
pub async fn answer(app: AppHandle, session_id: String, request_id: String, answers: Answers) -> Result<()> {
    {
        let agents = app.state::<Arc<Agents>>();
        if is_running(&agents, &session_id) {
            return answer_turn(&agents, &session_id, None, request_id, answers);
        }
    }
    let store = app.state::<Store>();
    let found = store
        .read_transcript(&session_id)
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Item>(v).ok())
        .find(|i| i.question.as_ref().is_some_and(|q| q.request_id == request_id));
    let Some(mut item) = found else {
        bail!("找不到这个问题");
    };
    let q = item.question.as_mut().unwrap();
    if !q.asynchronous || q.status != "pending" {
        bail!("这一轮已经结束，无法再回答");
    }
    let text = item::async_answer_text(&q.questions, &answers);
    if text.trim().is_empty() {
        bail!("回答不能为空");
    }
    q.status = "answered".into();
    q.answers = Some(answers);
    send(app.clone(), session_id.clone(), text, vec![]).await?;
    emit_item(&app, &store, &session_id, &item);
    Ok(())
}

pub fn is_running(agents: &Agents, session_id: &str) -> bool {
    agents.starting.lock().contains(session_id) || agents.running.lock().contains_key(session_id)
}

pub fn detail(store: &Store, id: &str) -> Result<SessionDetail> {
    let meta = store.read(|d| d.sessions.iter().find(|s| s.id == id).cloned()).ok_or("会话不存在")?;
    Ok(SessionDetail { items: store.read_transcript(id), meta })
}

pub fn delete(store: &Store, agents: &Agents, id: &str) -> Result<()> {
    stop(agents, id);
    store.write(|d| {
        d.sessions.retain(|s| s.id != id);
        Ok(())
    })?;
    store.delete_transcript(id);
    Ok(())
}

pub fn patch(store: &Store, id: &str, title: Option<String>, model: Option<String>, effort: Option<String>, fast: Option<bool>, access: Option<String>) -> Result<SessionMeta> {
    if let Some(e) = &effort {
        if valid_effort(e).is_none() {
            bail!("无效的思考强度: {e}");
        }
    }
    update_meta(store, id, |m| {
        if let Some(t) = title.filter(|t| !t.trim().is_empty()) {
            m.title = t.trim().to_string();
        }
        if let Some(model) = model {
            let model = Some(model.trim().to_string()).filter(|x| !x.is_empty());
            if model != m.model {
                // The reported model belongs to the old selection; refresh on the next turn.
                m.active_model = None;
                m.fast_state = None;
            }
            m.model = model;
        }
        if let Some(e) = effort.as_deref().and_then(valid_effort) {
            m.effort = Some(e);
        }
        if let Some(f) = fast {
            if m.fast != Some(f) {
                m.fast_state = None;
            }
            m.fast = Some(f);
        }
        if let Some(a) = access {
            m.access = a;
        }
    })
}

/// Append existing repos / worktrees / workspaces as additional working directories
/// for a session. Strictly append-only: once attached, entries stay for the session.
pub fn add_extra_scopes(store: &Store, agents: &Agents, id: &str, scopes: Vec<Scope>) -> Result<SessionMeta> {
    if is_running(agents, id) {
        bail!("会话正在运行中，请等待本轮结束后再添加工作目录");
    }
    let mut validated: Vec<Scope> = Vec::with_capacity(scopes.len());
    for scope in scopes {
        let canonical = match scope {
            Scope::Repo(rid) => {
                let repo = store.read(|d| d.repos.iter().find(|r| r.id == rid).cloned()).ok_or("仓库不存在")?;
                if !Path::new(&repo.path).is_dir() {
                    bail!("仓库目录不存在: {}", repo.path);
                }
                Scope::Repo(rid)
            }
            Scope::Workspace(wid) => {
                let ws = store.read(|d| d.workspaces.iter().find(|w| w.id == wid).cloned()).ok_or("工作区不存在")?;
                if ws.items.is_empty() {
                    bail!("工作区「{}」还没有成员目录", ws.name);
                }
                Scope::Workspace(wid)
            }
            Scope::Worktree(path) => {
                if !Path::new(&path).is_dir() {
                    bail!("工作树目录不存在: {path}");
                }
                Scope::Worktree(crate::proc::norm(&path))
            }
        };
        if !validated.iter().any(|s| same_scope(s, &canonical)) {
            validated.push(canonical);
        }
    }
    update_meta(store, id, |m| {
        for s in validated {
            if !same_scope(&m.scope, &s) && !m.extra_scopes.iter().any(|existing| same_scope(existing, &s)) {
                m.extra_scopes.push(s);
            }
        }
    })
}

/// The model each CLI uses when none is passed, read from its own config.
pub fn default_model(agent: &str) -> Option<String> {
    let home = dirs::home_dir()?;
    match agent {
        "claude" => {
            if let Some(m) = std::env::var("ANTHROPIC_MODEL").ok().filter(|m| !m.trim().is_empty()) {
                return Some(m.trim().to_string());
            }
            let text = std::fs::read_to_string(home.join(".claude").join("settings.json")).ok()?;
            let v: serde_json::Value = serde_json::from_str(&text).ok()?;
            v.get("model").and_then(|m| m.as_str()).map(str::trim).filter(|m| !m.is_empty()).map(String::from)
        }
        "antigravity" => {
            let text = std::fs::read_to_string(home.join(".gemini").join("antigravity-cli").join("settings.json")).ok()?;
            let v: serde_json::Value = serde_json::from_str(&text).ok()?;
            v.get("model")
                .and_then(|m| m.as_str())
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(|m| antigravity::strip_effort_suffix(m).0.to_string())
        }
        _ => codex_config_value("model"),
    }
}

/// A top-level string of Codex's `config.toml`.
fn codex_config_value(key: &str) -> Option<String> {
    let dir = std::env::var_os("CODEX_HOME").map(std::path::PathBuf::from).or_else(|| dirs::home_dir().map(|h| h.join(".codex")))?;
    let text = std::fs::read_to_string(dir.join("config.toml")).ok()?;
    toml_top_level_string(&text, key)
}

/// Reads `key = "value"` from the top-level table of a TOML document.
fn toml_top_level_string(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim() != key {
            continue;
        }
        let v = v.trim();
        let q = v.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let rest = &v[1..];
        let end = rest.find(q)?;
        let val = rest[..end].trim();
        return (!val.is_empty()).then(|| val.to_string());
    }
    None
}

pub fn clear_files(store: &Store, id: &str) -> Result<SessionMeta> {
    update_meta(store, id, |m| m.files.clear())
}

pub fn mark_read(store: &Store, id: &str) -> Result<SessionMeta> {
    update_meta(store, id, |m| m.unread = false)
}

pub fn check(bin: &str, agent: &str) -> AgentStatus {
    let path = crate::proc::resolve(bin);
    let version = path.as_ref().and_then(|p| {
        let mut cmd = crate::proc::command(&p.to_string_lossy());
        if agent == "antigravity" {
            cmd.env(antigravity::DISABLE_AUTO_UPDATE_ENV.0, antigravity::DISABLE_AUTO_UPDATE_ENV.1);
        }
        cmd.arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    });
    AgentStatus { agent: agent.into(), path: path.map(|p| p.to_string_lossy().into_owned()), version }
}

#[cfg(test)]
mod routing_tests {
    use super::*;

    #[test]
    fn answers_and_stops_are_consumed_only_by_the_matching_turn() {
        let agents = Agents::default();
        let (cancel, _rx) = tokio::sync::oneshot::channel();
        let (answers, mut received) = tokio::sync::mpsc::unbounded_channel();
        agents.running.lock().insert("s".into(), Running {
            turn: "new".into(), cancel: Some(cancel), answers, pending: ["q".into()].into(),
        });
        assert!(answer_turn(&agents, "s", Some("old"), "q".into(), Answers::new()).is_err());
        assert!(answer_turn(&agents, "s", Some("new"), "q".into(), Answers::new()).is_ok());
        assert!(answer_turn(&agents, "s", None, "q".into(), Answers::new()).is_err());
        assert!(received.try_recv().is_ok() && received.try_recv().is_err());
        assert!(!stop_turn(&agents, "s", Some("old")));
        assert!(stop_turn(&agents, "s", Some("new")));
        assert!(!stop(&agents, "s"));
        assert!(is_running(&agents, "s"));
    }
}
