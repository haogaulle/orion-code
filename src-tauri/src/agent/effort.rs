//! Reasoning effort: which levels a model offers, asked where each CLI itself
//! learns them.
//!
//! * **Claude Code** — the `initialize` control request of its stream-json
//!   protocol (what the Agent SDK sends) answers with every model the CLI can
//!   run and its `supportedEffortLevels`.
//! * **Codex** — its model catalog (`/backend-api/codex/models`, cached in
//!   `models_cache.json`) lists each model's `supported_reasoning_levels`; see
//!   [`super::models`].
//!
//! Every session Orion Code runs passes an explicit level (`--effort` /
//! `model_reasoning_effort`); new sessions take the one set in Settings.

use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EffortOption {
    pub id: String,
    pub desc: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct EffortList {
    pub levels: Vec<EffortOption>,
    /// The model the levels belong to (the CLI default resolved), if known.
    pub model: Option<String>,
    /// Whether the model offers fast mode, when the CLI says (Claude Code's
    /// `supportsFastMode`, the Codex catalog's service tiers).
    pub fast: Option<bool>,
    /// Where the list came from.
    pub source: String,
    /// Why the official list could not be used; `levels` is then a fallback.
    pub error: Option<String>,
}

/// Used when the official list can't be read.
const FALLBACK: &[(&str, &[&str])] = &[
    ("claude", &["low", "medium", "high", "xhigh", "max"]),
    ("codex", &["minimal", "low", "medium", "high", "xhigh"]),
    ("antigravity", &["low", "medium", "high", "xhigh", "max"]),
];

/// Level used for new sessions until one is set in Settings.
pub const DEFAULT_EFFORT: &str = "medium";

/// `effort` normalized, if it looks like a level name (`low`, `xhigh`, …).
/// The levels themselves come from the CLIs, so any short lowercase word passes.
pub fn valid_effort(effort: &str) -> Option<String> {
    let e = effort.trim().to_ascii_lowercase();
    (!e.is_empty() && e.len() <= 16 && e.bytes().all(|b| b.is_ascii_lowercase())).then_some(e)
}

fn fallback(agent: &str, model: Option<String>, source: &str, error: String) -> EffortList {
    let levels = FALLBACK.iter().find(|(a, _)| *a == agent).map(|(_, l)| *l).unwrap_or_default();
    EffortList { levels: levels.iter().map(|id| EffortOption { id: id.to_string(), desc: None }).collect(), model, fast: None, source: source.into(), error: Some(error) }
}

/// The levels `model` offers ("" = the CLI's default model).
pub fn levels(agent: &str, bin: &str, model: &str, refresh: bool) -> EffortList {
    let model = model.trim();
    if agent == "claude" {
        return match claude_models(bin, refresh) {
            Ok(ms) => claude_levels(&ms, model),
            Err(e) => fallback(agent, None, "内置列表", e),
        };
    }
    if agent == "antigravity" {
        return antigravity_levels(bin, model, refresh);
    }
    let model = if model.is_empty() { super::default_model("codex") } else { Some(model.to_string()) };
    let list = super::models::list("codex", bin, refresh);
    let Some(m) = model.clone() else {
        return fallback(agent, None, "内置列表", "未指定模型，Codex 配置中也没有 model".into());
    };
    let entry = list.models.iter().find(|o| o.id == m);
    let fast = entry.and_then(|o| o.fast);
    match entry.and_then(|o| o.efforts.clone()) {
        Some(levels) => EffortList { levels, model, fast, source: list.source, error: None },
        None => EffortList { fast, ..fallback(agent, model, "内置列表", format!("Codex 模型目录（{}）没有列出 {m} 的思考强度", list.source)) },
    }
}

fn antigravity_levels(bin: &str, model: &str, refresh: bool) -> EffortList {
    let list = super::models::list("antigravity", bin, refresh);
    let resolved = if model.is_empty() {
        super::default_model("antigravity")
            .or_else(|| list.models.first().map(|m| m.id.clone()))
    } else {
        Some(super::antigravity::strip_effort_suffix(model).0.to_string())
    };
    let Some(m) = resolved.clone() else {
        return EffortList {
            fast: Some(false),
            ..fallback("antigravity", None, "内置列表", list.error.unwrap_or_else(|| "未能获取 Antigravity 模型列表".into()))
        };
    };
    let (base, _) = super::antigravity::strip_effort_suffix(&m);
    let entry = list.models.iter().find(|o| o.id == m || o.id == base);
    let fast = entry.and_then(|o| o.fast).or(Some(false));
    match entry.and_then(|o| o.efforts.clone()) {
        Some(levels) => EffortList { levels, model: Some(base.to_string()), fast, source: list.source, error: None },
        None => EffortList {
            fast,
            ..fallback("antigravity", Some(base.to_string()), "内置列表", format!("Antigravity 模型列表（{}）没有列出 {base} 的思考强度", list.source))
        },
    }
}

fn claude_levels(models: &[Value], model: &str) -> EffortList {
    let s = |m: &Value, k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let want = if model.is_empty() { "default" } else { model };
    // The picker's value ("opus", "default"), else the model it resolves to.
    let found = models.iter().find(|m| s(m, "value") == want).or_else(|| models.iter().find(|m| s(m, "resolvedModel") == want));
    let Some(m) = found else {
        return fallback("claude", None, "内置列表", format!("Claude Code 的模型列表中没有 {want}"));
    };
    let resolved = Some(s(m, "resolvedModel")).filter(|x| !x.is_empty());
    let levels = if m.get("supportsEffort").and_then(Value::as_bool) == Some(true) {
        m.get("supportedEffortLevels")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(valid_effort)
            .map(|id| EffortOption { id, desc: None })
            .collect()
    } else {
        Vec::new()
    };
    let fast = Some(m.get("supportsFastMode").and_then(Value::as_bool) == Some(true));
    EffortList { levels, model: resolved, fast, source: "Claude Code".into(), error: None }
}

const TTL: Duration = Duration::from_secs(10 * 60);

fn claude_cache() -> &'static Mutex<HashMap<String, (Instant, Vec<Value>)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, Vec<Value>)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Claude Code's model list from its `initialize` answer, cached.
fn claude_models(bin: &str, refresh: bool) -> Result<Vec<Value>, String> {
    if !refresh {
        if let Some((at, v)) = claude_cache().lock().get(bin) {
            if at.elapsed() < TTL {
                return Ok(v.clone());
            }
        }
    }
    let v = claude_initialize(bin)?;
    claude_cache().lock().insert(bin.to_string(), (Instant::now(), v.clone()));
    Ok(v)
}

fn claude_initialize(bin: &str) -> Result<Vec<Value>, String> {
    let path = crate::proc::resolve(bin).ok_or_else(|| format!("找不到 Claude Code 命令行（{bin}）"))?;
    let mut cmd = crate::proc::command(&path.to_string_lossy());
    if let Some(home) = dirs::home_dir() {
        cmd.current_dir(home);
    }
    let mut child = cmd
        .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动 Claude Code：{e}"))?;
    let mut stdin = child.stdin.take().ok_or("无法写入 Claude Code")?;
    let stdout = child.stdout.take().ok_or("无法读取 Claude Code")?;
    let req = r#"{"type":"control_request","request_id":"orion-init","request":{"subtype":"initialize"}}"#;
    let sent = writeln!(stdin, "{req}").and_then(|_| stdin.flush());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Some(ms) = init_models(&line) {
                let _ = tx.send(ms);
                return;
            }
        }
    });
    let got = sent.ok().and_then(|_| rx.recv_timeout(Duration::from_secs(30)).ok());
    // Stdin stays open until here so the CLI doesn't exit before answering.
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    got.ok_or_else(|| "Claude Code 未返回模型列表（版本过旧或启动失败）".into())
}

/// The `models` of an `initialize` control response line.
fn init_models(line: &str) -> Option<Vec<Value>> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type").and_then(Value::as_str) != Some("control_response") {
        return None;
    }
    let r = v.get("response")?;
    if r.get("request_id").and_then(Value::as_str) != Some("orion-init") {
        return None;
    }
    Some(r.pointer("/response/models").and_then(Value::as_array).cloned().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effort_names_are_short_words() {
        assert_eq!(valid_effort(" High ").as_deref(), Some("high"));
        assert_eq!(valid_effort("xhigh").as_deref(), Some("xhigh"));
        assert_eq!(valid_effort(""), None);
        assert_eq!(valid_effort("high\"; rm"), None);
    }

    #[test]
    fn reads_claude_initialize_models() {
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"orion-init","response":{"models":[
            {"value":"default","resolvedModel":"claude-opus-5-5","supportsFastMode":true,"supportsEffort":true,"supportedEffortLevels":["low","medium","high","xhigh","max"]},
            {"value":"claude-opus-4-6","resolvedModel":"claude-opus-4-6","supportsEffort":true,"supportedEffortLevels":["low","medium","high","max"]},
            {"value":"claude-haiku-4-5-20251001","resolvedModel":"claude-haiku-4-5-20251001"}]}}}"#;
        let ms = init_models(&line.replace('\n', "")).unwrap();
        let d = claude_levels(&ms, "");
        assert_eq!(d.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(d.levels.len(), 5);
        assert_eq!(d.fast, Some(true));
        let o = claude_levels(&ms, "claude-opus-4-6");
        assert!(!o.levels.iter().any(|l| l.id == "xhigh"));
        assert!(claude_levels(&ms, "claude-haiku-4-5-20251001").levels.is_empty());
        assert_eq!(o.fast, Some(false));
        let x = claude_levels(&ms, "some-relay-model");
        assert!(x.error.is_some() && !x.levels.is_empty());
        assert!(init_models(r#"{"type":"system","subtype":"init"}"#).is_none());
    }
}
