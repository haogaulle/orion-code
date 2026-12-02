//! Reasoning effort: the levels each CLI accepts, and which level a CLI runs
//! with when none is passed.
//!
//! Neither CLI reports the effort in its streamed output, but both record it
//! in their own session logs: Claude Code on each assistant line of
//! `<config>/projects/<cwd>/<id>.jsonl`, Codex in the `turn_context` lines of
//! `<CODEX_HOME>/sessions/**/rollout-*-<thread id>.jsonl`. After a turn we
//! read it back from there.

use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Levels each CLI accepts: Claude Code `--effort`, Codex
/// `model_reasoning_effort`. Not every model supports every level.
pub const EFFORTS: &[(&str, &[&str])] = &[
    ("claude", &["low", "medium", "high", "xhigh", "max"]),
    ("codex", &["minimal", "low", "medium", "high", "xhigh"]),
];

/// `effort` normalized, if the agent's CLI accepts it.
pub fn valid_effort(agent: &str, effort: &str) -> Option<String> {
    let e = effort.trim().to_ascii_lowercase();
    EFFORTS.iter().find(|(a, _)| *a == agent).and_then(|(_, l)| l.contains(&e.as_str()).then_some(e))
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).or_else(|| dirs::home_dir().map(|h| h.join(".codex")))
}

/// The level the CLI's own configuration sets, if any. For Codex without one,
/// the default its model catalog lists for `model` (or the configured model).
pub fn default_effort(agent: &str, model: Option<&str>) -> Option<String> {
    if agent == "claude" {
        let env = super::models::claude_env();
        if let Some(e) = env.get("CLAUDE_CODE_EFFORT_LEVEL").and_then(|e| valid_effort(agent, e)) {
            return Some(e);
        }
        let dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).or_else(|| dirs::home_dir().map(|h| h.join(".claude")))?;
        let v = read_json(&dir.join("settings.json"))?;
        return v.get("effortLevel").and_then(Value::as_str).and_then(|e| valid_effort(agent, e));
    }
    let home = codex_home()?;
    let cfg: Option<toml::Table> = std::fs::read_to_string(home.join("config.toml")).ok().and_then(|t| t.parse().ok());
    let get = |key: &str| -> Option<String> {
        let cfg = cfg.as_ref()?;
        let profile = cfg.get("profile").and_then(|p| p.as_str()).and_then(|p| cfg.get("profiles")?.get(p)?.get(key)?.as_str());
        profile.or_else(|| cfg.get(key)?.as_str()).map(String::from)
    };
    if let Some(e) = get("model_reasoning_effort").and_then(|e| valid_effort(agent, &e)) {
        return Some(e);
    }
    let model = model.map(String::from).or_else(|| get("model"))?;
    codex_catalog_default(&home, &model)
}

/// `default_reasoning_level` of `model` in Codex's cached model catalog.
fn codex_catalog_default(home: &Path, model: &str) -> Option<String> {
    let v = read_json(&home.join("models_cache.json"))?;
    v.get("models")?
        .as_array()?
        .iter()
        .find(|m| m.get("slug").and_then(Value::as_str) == Some(model))
        .and_then(|m| m.get("default_reasoning_level").and_then(Value::as_str))
        .and_then(|e| valid_effort("codex", e))
}

/// The last `max` bytes of a file, as lines (the first, possibly cut, dropped).
fn tail_lines(path: &Path, max: u64) -> Vec<String> {
    let Ok(mut f) = std::fs::File::open(path) else { return Vec::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    lines
}

const TAIL: u64 = 2 * 1024 * 1024;

/// The level Claude Code ran the last turn of session `id` (run in `cwd`) with.
pub fn claude_turn_effort(cwd: &str, id: &str) -> Option<String> {
    let projects = super::resume::claude_projects_dir()?;
    let file = format!("{id}.jsonl");
    let path = super::resume::project_folder(&super::resume::real_cwd(cwd))
        .map(|f| projects.join(f).join(&file))
        .filter(|p| p.is_file())
        .or_else(|| std::fs::read_dir(&projects).ok()?.flatten().map(|e| e.path().join(&file)).find(|p| p.is_file()))?;
    claude_effort_in(&tail_lines(&path, TAIL))
}

fn claude_effort_in(lines: &[String]) -> Option<String> {
    lines.iter().rev().find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        if v.get("type").and_then(Value::as_str) != Some("assistant") {
            return None;
        }
        v.get("effort").and_then(Value::as_str).and_then(|e| valid_effort("claude", e))
    })
}

/// The level Codex ran the last turn of thread `id` with: what its rollout
/// records, else its catalog default for the model the turn used.
pub fn codex_turn_effort(id: &str) -> Option<String> {
    let home = codex_home()?;
    let path = find_rollout(&home.join("sessions"), id)?;
    let (effort, model) = codex_effort_in(&tail_lines(&path, TAIL))?;
    effort.or_else(|| codex_catalog_default(&home, model.as_deref()?))
}

/// (effort, model) of the last `turn_context` line.
fn codex_effort_in(lines: &[String]) -> Option<(Option<String>, Option<String>)> {
    lines.iter().rev().find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        if v.get("type").and_then(Value::as_str) != Some("turn_context") {
            return None;
        }
        let p = v.get("payload")?;
        let effort = p.get("effort").or_else(|| p.get("reasoning_effort")).and_then(Value::as_str).and_then(|e| valid_effort("codex", e));
        Some((effort, p.get("model").and_then(Value::as_str).map(String::from)))
    })
}

/// `sessions/YYYY/MM/DD/rollout-…-<id>.jsonl`, newest folders first.
fn find_rollout(dir: &Path, id: &str) -> Option<PathBuf> {
    let suffix = format!("{id}.jsonl");
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    entries.sort();
    entries.reverse();
    for p in entries {
        if p.is_dir() {
            if let Some(f) = find_rollout(&p, id) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&suffix)) {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_effort_per_agent() {
        assert_eq!(valid_effort("claude", " High ").as_deref(), Some("high"));
        assert_eq!(valid_effort("claude", "max").as_deref(), Some("max"));
        assert_eq!(valid_effort("codex", "max"), None);
        assert_eq!(valid_effort("codex", "minimal").as_deref(), Some("minimal"));
        assert_eq!(valid_effort("claude", ""), None);
    }

    #[test]
    fn reads_claude_effort_from_last_assistant_line() {
        let lines = [
            r#"{"type":"assistant","effort":"high","message":{}}"#,
            r#"{"type":"assistant","effort":"medium","perTurnEffort":"medium"}"#,
            r#"{"type":"last-prompt"}"#,
        ]
        .map(String::from);
        assert_eq!(claude_effort_in(&lines).as_deref(), Some("medium"));
        assert_eq!(claude_effort_in(&[r#"{"type":"user"}"#.to_string()]), None);
    }

    #[test]
    fn reads_codex_effort_from_turn_context() {
        let lines = [
            r#"{"type":"turn_context","payload":{"model":"gpt-a","effort":"high"}}"#,
            r#"{"type":"turn_context","payload":{"model":"gpt-b","effort":null}}"#,
            r#"{"type":"event_msg","payload":{}}"#,
        ]
        .map(String::from);
        assert_eq!(codex_effort_in(&lines), Some((None, Some("gpt-b".into()))));
        assert_eq!(codex_effort_in(&lines[..1]), Some((Some("high".into()), Some("gpt-a".into()))));
    }

    #[test]
    fn finds_newest_rollout() {
        let d = std::env::temp_dir().join(format!("orion-rollout-{}", crate::store::new_id()));
        let day = d.join("2026").join("12").join("02");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("rollout-2026-12-02T10-00-00-abc.jsonl"), "").unwrap();
        assert!(find_rollout(&d, "abc").is_some());
        assert!(find_rollout(&d, "zzz").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
