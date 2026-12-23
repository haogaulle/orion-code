//! Persistent application state (repos, workspaces, session metadata, settings)
//! kept in a single JSON file, plus per-session JSONL transcripts.

use crate::error::Result;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repo {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub origin_url: Option<String>,
    pub added_at: i64,
    /// Commands that start the project. Worktrees and workspaces of this repository
    /// use them too, each run in its own copy of the repository.
    #[serde(default)]
    pub run_configs: Vec<RunConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunConfig {
    pub id: String,
    pub name: String,
    /// Typed into a new terminal; several lines run one after another.
    pub command: String,
    /// Folder relative to the repository root ("" for the root).
    #[serde(default)]
    pub cwd: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceItem {
    pub repo_id: String,
    /// Name of the member within the workspace (unique there): the top-level
    /// folder it shows as in the workspace's file tree.
    pub name: String,
    /// Where the repository or worktree really is; it stays there; the
    /// workspace only refers to it.
    pub path: String,
    pub branch: String,
    #[serde(default)]
    pub base: Option<String>,
    /// Whether the branch was created by us (so it can be cleaned up).
    #[serde(default)]
    pub created_branch: bool,
    /// Whether the worktree was created for this workspace, so removing the
    /// member may delete it too. Members added from existing worktrees or
    /// repository folders are only ever detached.
    #[serde(default)]
    pub created_worktree: bool,
    /// Working directories relative to `path` (empty means the worktree root itself).
    /// Inherited from the worktree and kept in sync when the worktree's working directories change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_dirs: Vec<String>,
}

#[cfg(test)]
impl WorkspaceItem {
    /// Effective working directories on disk (`[path/d, ...]` when set, else `[path]`).
    pub fn effective_paths(&self) -> Vec<String> {
        crate::worktrees::join_work_dirs(&self.path, &self.work_dirs)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub name: String,
    /// The workspace's own folder, `<app data>/workspaces/<id>`, managed by the
    /// app: it holds only AGENTS.md / CLAUDE.md and a .code-workspace file and
    /// is the working directory of its AI sessions and default terminal.
    /// Members live wherever they are.
    pub path: String,
    pub created_at: i64,
    pub items: Vec<WorkspaceItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum Scope {
    Repo(String),
    Workspace(String),
    /// A single linked worktree of an imported repository; the id is its path.
    Worktree(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchedFile {
    pub path: String,
    pub kind: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    /// "claude" | "codex" | "antigravity"
    pub agent: String,
    pub scope: Scope,
    pub cwd: String,
    #[serde(default)]
    pub agent_session_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// The model the CLI reported it actually ran with on the last turn.
    #[serde(default)]
    pub active_model: Option<String>,
    /// Reasoning effort passed to the CLI; set for every session Orion Code creates
    /// (older sessions get the Settings default on their next turn).
    #[serde(default)]
    pub effort: Option<String>,
    /// Fast mode passed to the CLI (Claude Code `fastMode`, Codex `service_tier`);
    /// `None` for sessions from before it was tracked (the CLI's own setting applies).
    #[serde(default)]
    pub fast: Option<bool>,
    /// Fast mode as the CLI reported it on the last turn ("on" | "off" | "cooldown"; Claude Code only).
    #[serde(default)]
    pub fast_state: Option<String>,
    /// "readonly" | "edit" | "full"
    pub access: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// "idle" | "running" | "error"
    pub status: String,
    #[serde(default)]
    pub files: Vec<TouchedFile>,
    #[serde(default)]
    pub turns: u32,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    /// A turn finished (done or failed) since the user last looked at this session.
    #[serde(default)]
    pub unread: bool,
    /// The running turn waits for the user to answer a question the agent asked.
    #[serde(default)]
    pub waiting: bool,
    /// Additional existing repos / worktrees / workspaces attached to this session
    /// as working directories (append-only; once added they stay for the session).
    #[serde(default)]
    pub extra_scopes: Vec<Scope>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Opener {
    pub id: String,
    pub name: String,
    pub program: String,
    /// `{path}` is replaced with the target path.
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub clone_root: String,
    pub claude_bin: String,
    pub codex_bin: String,
    pub antigravity_bin: String,
    pub default_agent: String,
    pub default_access: String,
    /// Model new Claude Code sessions start with; empty uses the CLI's default.
    pub claude_model: String,
    /// Reasoning effort new Claude Code sessions start with.
    pub claude_effort: String,
    /// Model new Codex sessions start with; empty uses the CLI's default.
    pub codex_model: String,
    /// Reasoning effort new Codex sessions start with.
    pub codex_effort: String,
    /// Model new Antigravity sessions start with; empty uses the CLI's default.
    pub antigravity_model: String,
    /// Reasoning effort new Antigravity sessions start with.
    pub antigravity_effort: String,
    /// Whether new Claude Code sessions start in fast mode.
    pub claude_fast: bool,
    /// Whether new Codex sessions start in fast mode.
    pub codex_fast: bool,
    /// Whether new Antigravity sessions start in fast mode (used if the CLI exposes a speed option).
    pub antigravity_fast: bool,
    pub openers: Vec<Opener>,
    pub motion: MotionSettings,
    pub managed_skills: bool,
    /// Extra folders scanned for skills / prompt commands.
    pub skill_dirs: Vec<String>,
    /// Agent that writes AI commit messages: "" (follow `default_agent`) | "claude" | "codex" | "antigravity".
    pub commit_agent: String,
    /// Model for commit messages; empty uses the CLI's default.
    pub commit_model: String,
    /// System prompt for commit messages; empty uses the built-in one.
    pub commit_prompt: String,
    /// Shell for integrated terminals (program plus optional arguments); empty picks the platform default.
    pub terminal_shell: String,
    /// CSS font-family list for terminals (e.g. a Nerd Font); empty uses the built-in monospace stack.
    pub terminal_font_family: String,
    /// Terminal font size in px; 0 uses the default.
    pub terminal_font_size: u32,
    /// Layout of repo / worktree / workspace views: "chat" (the default: AI sessions fill the view;
    /// files, branches, changes and terminal sit in a right side panel) or "tabs" (top tabs).
    pub layout: String,
    /// Color theme preference: "system" (follow OS), "light", or "dark".
    pub theme: String,
}

impl Settings {
    /// Configured CLI binary name/path for `agent`.
    pub fn bin_of(&self, agent: &str) -> String {
        match agent {
            "codex" => self.codex_bin.clone(),
            "antigravity" => self.antigravity_bin.clone(),
            _ => self.claude_bin.clone(),
        }
    }

    /// (model, effort) a new session of `agent` starts with.
    pub fn session_defaults(&self, agent: &str) -> (String, String) {
        let (m, e) = match agent {
            "codex" => (&self.codex_model, &self.codex_effort),
            "antigravity" => (&self.antigravity_model, &self.antigravity_effort),
            _ => (&self.claude_model, &self.claude_effort),
        };
        (m.trim().to_string(), crate::agent::valid_effort(e).unwrap_or_else(|| crate::agent::DEFAULT_EFFORT.into()))
    }

    /// Whether a new session of `agent` starts in fast mode.
    pub fn default_fast(&self, agent: &str) -> bool {
        match agent {
            "codex" => self.codex_fast,
            "antigravity" => self.antigravity_fast,
            _ => self.claude_fast,
        }
    }
}

/// Animations in the AI session view. Missing fields (older state.json) default to on.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MotionSettings {
    /// Master switch: off disables every effect below.
    pub enabled: bool,
    /// Live status line, tool-card sweep, check-mark drawing, streaming caret.
    pub shimmer: bool,
    /// Rolling token counter, turn summary and confetti when a turn finishes.
    pub finale: bool,
}

impl Default for MotionSettings {
    fn default() -> Self {
        MotionSettings { enabled: true, shimmer: true, finale: true }
    }
}

impl Default for Settings {
    fn default() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let base = home.join("OrionCode");
        Settings {
            clone_root: base.join("repos").to_string_lossy().into(),
            claude_bin: "claude".into(),
            codex_bin: "codex".into(),
            antigravity_bin: "agy".into(),
            default_agent: "claude".into(),
            default_access: "edit".into(),
            claude_model: String::new(),
            claude_effort: crate::agent::DEFAULT_EFFORT.into(),
            codex_model: String::new(),
            codex_effort: crate::agent::DEFAULT_EFFORT.into(),
            antigravity_model: String::new(),
            antigravity_effort: crate::agent::DEFAULT_EFFORT.into(),
            claude_fast: false,
            codex_fast: false,
            antigravity_fast: false,
            openers: default_openers(),
            motion: MotionSettings::default(),
            managed_skills: false,
            skill_dirs: vec![],
            commit_agent: String::new(),
            commit_model: String::new(),
            commit_prompt: String::new(),
            terminal_shell: String::new(),
            terminal_font_family: String::new(),
            terminal_font_size: 0,
            layout: "chat".into(),
            theme: "system".into(),
        }
    }
}

/// Clamp a theme string to one of the supported values.
pub fn normalize_theme(s: &str) -> &'static str {
    match s {
        "dark" => "dark",
        "light" => "light",
        _ => "system",
    }
}

pub fn default_openers() -> Vec<Opener> {
    let o = |id: &str, name: &str, program: &str, args: &[&str]| Opener {
        id: id.into(),
        name: name.into(),
        program: program.into(),
        args: args.iter().map(|s| s.to_string()).collect(),
    };
    vec![o("vscode", "VS Code", "code", &["{path}"])]
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StringOrVec {
    One(String),
    Many(Vec<String>),
}

fn deserialize_worktree_dirs<'de, D>(deserializer: D) -> std::result::Result<BTreeMap<String, Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = BTreeMap::<String, StringOrVec>::deserialize(deserializer)?;
    let mut out = BTreeMap::new();
    for (k, v) in raw {
        let list = match v {
            StringOrVec::One(s) => vec![s],
            StringOrVec::Many(vs) => vs,
        };
        let cleaned = crate::worktrees::dedup_clean_work_dirs(list);
        if !cleaned.is_empty() {
            out.insert(k, cleaned);
        }
    }
    Ok(out)
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Data {
    pub repos: Vec<Repo>,
    pub workspaces: Vec<Workspace>,
    pub sessions: Vec<SessionMeta>,
    pub settings: Settings,
    /// Per-worktree custom working directories (normalised worktree root path -> ordered normalised relative subdirs).
    /// Also deserialises legacy single-string values from older `state.json` files.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "deserialize_worktree_dirs")]
    pub worktree_dirs: BTreeMap<String, Vec<String>>,
}

impl Data {
    /// Custom relative working directories configured for `wt_path` (empty means root).
    pub fn worktree_work_dirs(&self, wt_path: &str) -> Vec<String> {
        self.worktree_dirs
            .iter()
            .find(|(k, _)| crate::worktrees::same_path(k, wt_path))
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    /// Set or clear (empty) the custom working directories of `wt_path`.
    pub fn set_worktree_work_dirs(&mut self, wt_path: &str, work_dirs: Vec<String>) {
        self.worktree_dirs.retain(|k, _| !crate::worktrees::same_path(k, wt_path));
        let cleaned = crate::worktrees::dedup_clean_work_dirs(work_dirs);
        if !cleaned.is_empty() {
            self.worktree_dirs.insert(crate::proc::norm(wt_path), cleaned);
        }
    }

    /// Move a worktree's working directories entry from `from` to `to`, returning the list if present.
    pub fn move_worktree_work_dirs(&mut self, from: &str, to: &str) -> Vec<String> {
        let cur = self.worktree_work_dirs(from);
        self.worktree_dirs.retain(|k, _| !crate::worktrees::same_path(k, from) && !crate::worktrees::same_path(k, to));
        if !cur.is_empty() {
            self.worktree_dirs.insert(crate::proc::norm(to), cur.clone());
        }
        cur
    }

    /// Remove any custom working directories entry for `wt_path`.
    pub fn remove_worktree_work_dirs(&mut self, wt_path: &str) -> bool {
        let before = self.worktree_dirs.len();
        self.worktree_dirs.retain(|k, _| !crate::worktrees::same_path(k, wt_path));
        self.worktree_dirs.len() != before
    }
}

pub struct Store {
    dir: PathBuf,
    data: Mutex<Data>,
}

impl Store {
    pub fn load(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(dir.join("sessions"))?;
        let file = dir.join("state.json");
        let mut data: Data = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::error!("state.json unreadable ({e}); backing up and starting fresh");
                let _ = fs::copy(&file, dir.join("state.json.bak"));
                Data::default()
            }),
            Err(_) => Data::default(),
        };
        // Sessions can't be running across restarts.
        for s in &mut data.sessions {
            if s.status == "running" {
                s.status = "idle".into();
            }
            s.waiting = false;
        }
        // Keep workspace member work_dirs in sync with the worktree source of truth.
        let dirs = data.worktree_dirs.clone();
        for w in &mut data.workspaces {
            for i in &mut w.items {
                i.work_dirs = dirs
                    .iter()
                    .find(|(k, _)| crate::worktrees::same_path(k, &i.path))
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
            }
        }
        // The built-in ChatGPT opener was removed; drop it from older settings.
        data.settings.openers.retain(|o| o.id != "chatgpt");
        if data.settings.openers.is_empty() {
            data.settings.openers = default_openers();
        }
        Ok(Store { dir, data: Mutex::new(data) })
    }

    /// Read access.
    pub fn read<T>(&self, f: impl FnOnce(&Data) -> T) -> T {
        f(&self.data.lock())
    }

    /// Mutate and persist.
    pub fn write<T>(&self, f: impl FnOnce(&mut Data) -> Result<T>) -> Result<T> {
        let mut guard = self.data.lock();
        let out = f(&mut guard)?;
        self.persist(&guard)?;
        Ok(out)
    }

    fn persist(&self, data: &Data) -> Result<()> {
        let tmp = self.dir.join("state.json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(data)?)?;
        fs::rename(&tmp, self.dir.join("state.json"))?;
        Ok(())
    }

    pub fn skill_library(&self) -> PathBuf {
        self.dir.join("skill-library")
    }

    /// The app-managed folder of a workspace.
    pub fn workspace_dir(&self, ws_id: &str) -> PathBuf {
        self.dir.join("workspaces").join(ws_id)
    }

    /// Where generated `.code-workspace` files for multi-workdir worktrees are saved.
    pub fn worktree_workspaces_dir(&self) -> PathBuf {
        self.dir.join("worktree-workspaces")
    }

    pub fn transcript_path(&self, session_id: &str) -> PathBuf {
        self.dir.join("sessions").join(format!("{session_id}.jsonl"))
    }

    pub fn append_transcript(&self, session_id: &str, value: &serde_json::Value) -> Result<()> {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.transcript_path(session_id))?;
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        f.write_all(&line)?;
        Ok(())
    }

    /// Replay a transcript: later records with the same `id` replace earlier ones
    /// but keep their original position.
    pub fn read_transcript(&self, session_id: &str) -> Vec<serde_json::Value> {
        let Ok(text) = fs::read_to_string(self.transcript_path(session_id)) else {
            return vec![];
        };
        let mut order: Vec<serde_json::Value> = Vec::new();
        let mut index: std::collections::HashMap<String, usize> = Default::default();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            let id = v.get("id").and_then(|x| x.as_str()).unwrap_or_default().to_string();
            if let Some(&i) = index.get(&id) {
                order[i] = v;
            } else {
                index.insert(id, order.len());
                order.push(v);
            }
        }
        order
    }

    /// Delete the sessions (with transcripts and attachments) whose scope matches.
    pub fn drop_sessions(&self, matches: impl Fn(&Scope) -> bool) -> Result<()> {
        let ids: Vec<String> = self.read(|d| d.sessions.iter().filter(|s| matches(&s.scope)).map(|s| s.id.clone()).collect());
        if ids.is_empty() {
            return Ok(());
        }
        for id in &ids {
            self.delete_transcript(id);
        }
        self.write(|d| {
            d.sessions.retain(|s| !ids.contains(&s.id));
            Ok(())
        })
    }

    /// Remove matching entries from every session's `extra_scopes` without deleting the sessions.
    pub fn prune_extra_scopes(&self, matches: impl Fn(&Scope) -> bool) -> Result<()> {
        let has_any = self.read(|d| d.sessions.iter().any(|s| s.extra_scopes.iter().any(&matches)));
        if !has_any {
            return Ok(());
        }
        self.write(|d| {
            for s in &mut d.sessions {
                s.extra_scopes.retain(|es| !matches(es));
            }
            Ok(())
        })
    }

    pub fn delete_transcript(&self, session_id: &str) {
        let _ = fs::remove_file(self.transcript_path(session_id));
        let _ = fs::remove_dir_all(self.attachments_dir(session_id));
    }

    /// Where pasted/dropped attachments of a session are saved.
    pub fn attachments_dir(&self, session_id: &str) -> PathBuf {
        self.dir.join("attachments").join(session_id)
    }
}

pub fn ensure_dir(p: &Path) -> Result<()> {
    fs::create_dir_all(p)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_theme_clamps_values() {
        assert_eq!(normalize_theme("dark"), "dark");
        assert_eq!(normalize_theme("light"), "light");
        assert_eq!(normalize_theme("system"), "system");
        assert_eq!(normalize_theme(""), "system");
        assert_eq!(normalize_theme("sepia"), "system");
    }

    #[test]
    fn managed_skills_opt_in_preserves_custom_dirs() {
        let mut settings: Settings = serde_json::from_str(r#"{"skillDirs":["~/original"]}"#).unwrap();
        assert!(!settings.managed_skills);
        settings.managed_skills = true;
        let saved = serde_json::to_value(settings).unwrap();
        assert_eq!(saved["managedSkills"], true);
        let restored: Settings = serde_json::from_value(saved).unwrap();
        assert!(restored.managed_skills);
        assert_eq!(restored.skill_dirs, ["~/original"]);
    }

    #[test]
    fn settings_without_theme_defaults_to_system() {
        let s: Settings = serde_json::from_str(r#"{"layout":"tabs"}"#).unwrap();
        assert_eq!(s.theme, "system");
        assert_eq!(s.layout, "tabs");
    }

    #[test]
    fn settings_theme_roundtrip() {
        let mut s = Settings::default();
        s.theme = "dark".into();
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.theme, "dark");
    }

    #[test]
    fn session_extra_scopes_default_and_roundtrip() {
        let legacy = r#"{
            "id": "s1",
            "title": "t",
            "agent": "claude",
            "scope": { "kind": "repo", "id": "r1" },
            "cwd": "/r1",
            "access": "edit",
            "createdAt": 1,
            "updatedAt": 2,
            "status": "idle"
        }"#;
        let mut meta: SessionMeta = serde_json::from_str(legacy).unwrap();
        assert!(meta.extra_scopes.is_empty());

        meta.extra_scopes = vec![
            Scope::Repo("r2".into()),
            Scope::Worktree("/r2-wt".into()),
            Scope::Workspace("w1".into()),
        ];
        let json = serde_json::to_string(&meta).unwrap();
        assert!(json.contains("\"extraScopes\""));
        let back: SessionMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(back.extra_scopes, meta.extra_scopes);
    }

    #[test]
    fn worktree_dirs_legacy_and_multi_roundtrip() {
        let dir = std::env::temp_dir().join(format!("orion-store-wd-{}", new_id()));
        fs::create_dir_all(&dir).unwrap();
        let legacy = r#"{
            "repos": [],
            "workspaces": [{
                "id": "w1",
                "name": "ws",
                "path": "/ws",
                "createdAt": 1,
                "items": [{
                    "repoId": "r1",
                    "name": "app-pay",
                    "path": "/wt/one",
                    "branch": "feat",
                    "createdBranch": false,
                    "createdWorktree": false,
                    "workDir": "services/pay"
                }]
            }],
            "sessions": [],
            "worktreeDirs": {
                "/wt/one": "services/pay",
                "/wt/two": ["apps/web", "packages/shared", "./apps\\web/"]
            }
        }"#;
        fs::write(dir.join("state.json"), legacy).unwrap();
        let store = Store::load(dir.clone()).unwrap();
        assert_eq!(store.read(|d| d.worktree_work_dirs("/wt/one")), vec!["services/pay"]);
        assert_eq!(store.read(|d| d.worktree_work_dirs("/wt/two")), vec!["apps/web", "packages/shared"]);
        assert_eq!(store.read(|d| d.workspaces[0].items[0].work_dirs.clone()), vec!["services/pay"]);

        // Persist and reload as multi-dir array format.
        store.write(|d| {
            d.set_worktree_work_dirs("/wt/one", vec!["services/pay".into(), "packages/shared".into()]);
            Ok(())
        }).unwrap();
        let reloaded = Store::load(dir.clone()).unwrap();
        assert_eq!(reloaded.read(|d| d.worktree_work_dirs("/wt/one")), vec!["services/pay", "packages/shared"]);
        assert_eq!(reloaded.read(|d| d.workspaces[0].items[0].work_dirs.clone()), vec!["services/pay", "packages/shared"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
