//! Driver for `agy acp`: Agent Client Protocol (ACP v1) JSON-RPC 2.0 over stdio,
//! one message per line. Each turn starts an `agy acp` process, initializes it,
//! creates or resumes a session, applies mode/model/thought_level config options,
//! runs one `session/prompt`, and closes stdin when the turn ends.

use super::effort::EffortOption;
use super::item::*;
use super::models::ModelOption;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// Environment variable disabling CLI auto-update side effects when Orion spawns `agy`.
pub const DISABLE_AUTO_UPDATE_ENV: (&str, &str) = ("AGY_CLI_DISABLE_AUTO_UPDATE", "true");

/// Maximum image size (bytes) embedded directly as base64 in ACP `session/prompt`.
const MAX_INLINE_IMAGE: u64 = 10 * 1024 * 1024;

/// Everything one Antigravity ACP turn needs.
#[derive(Clone, Debug, Default)]
pub struct AntigravityTurn {
    pub cwd: String,
    pub prompt: String,
    /// Image attachments, embedded natively as ACP image ContentBlocks when supported.
    pub images: Vec<String>,
    /// Existing ACP session id to resume, if any.
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub fast: Option<bool>,
    /// "readonly" | "edit" | "full"
    pub access: String,
    /// Workspace member roots (editable alongside `cwd` in `edit` mode).
    pub work_dirs: Vec<String>,
    /// Extra directories (skills, attachments) allowed for read access.
    pub read_dirs: Vec<String>,
}

/// Model & capability snapshot discovered from a lightweight `agy acp` probe.
#[derive(Clone, Debug, Default)]
pub struct AcpProbe {
    pub models: Vec<ModelOption>,
    pub default_model: Option<String>,
    pub efforts_for_default: Option<Vec<EffortOption>>,
    pub has_speed: bool,
}

const INIT: i64 = 0;
const SESSION: i64 = 1;
const CONFIG_BASE: i64 = 10;
const PROMPT: i64 = 100;
const CLOSE: i64 = 101;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Init,
    Session,
    Configuring,
    Prompting,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfigStep {
    Mode,
    Model,
    Effort,
    Speed,
}

#[derive(Clone, Debug)]
struct ConfigOption {
    id: String,
    category: String,
    kind: String, // "select" | "boolean"
    current_value: Value,
    options: Vec<ConfigChoice>,
}

#[derive(Clone, Debug)]
struct ConfigChoice {
    value: String,
    name: String,
    description: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct ToolState {
    item_id: String,
    name: String,
    kind: String,
    title: String,
    status: String,
    raw_input: Value,
    raw_output: Option<String>,
    text_outputs: Vec<String>,
    diffs: Vec<(String, Option<String>, String)>, // (path, old_text, new_text)
    locations: Vec<String>,
    touched: bool,
}

#[derive(Clone, Debug)]
struct FieldSchema {
    key: String,
    kind: String, // "string" | "array" | "boolean" | "number" | "integer"
    /// Map display label -> schema enum/const value, when options are titled.
    label_to_value: HashMap<String, String>,
}

enum PendingAsk {
    Elicitation {
        raw_id: Value,
        fields: Vec<FieldSchema>,
        item: Item,
    },
    PermissionQuestion {
        raw_id: Value,
        /// Map display label -> ACP `optionId`.
        option_ids: HashMap<String, String>,
        item: Item,
    },
}

pub struct AntigravityParser {
    cfg: AntigravityTurn,
    /// Prefix for item ids within this turn.
    turn: String,
    phase: Phase,
    session_id: Option<String>,
    /// Agent capabilities advertised in `initialize`.
    cap_resume: bool,
    cap_load: bool,
    cap_close: bool,
    cap_additional_dirs: bool,
    cap_prompt_image: bool,
    /// Latest session `configOptions` reported by the ACP server.
    config_options: Vec<ConfigOption>,
    /// Remaining config updates to apply before `session/prompt`.
    pending_configs: Vec<ConfigStep>,
    next_config_id: i64,
    /// Current streaming assistant text segment: (item_id, message_key, accumulated_text).
    active_msg: Option<(String, String, String)>,
    /// Current streaming reasoning segment: (item_id, message_key, accumulated_text).
    active_thought: Option<(String, String, String)>,
    seg_seq: u32,
    /// Tool calls seen during this turn, keyed by ACP `toolCallId`.
    tools: HashMap<String, ToolState>,
    /// Pending user questions awaiting answers, keyed by stringified JSON-RPC id.
    pending: HashMap<String, PendingAsk>,
    /// Wall-clock start of `session/prompt`, for `duration_ms`.
    prompt_started: Option<Instant>,
    /// Latest cumulative USD cost reported via `usage_update` (if currency == "USD").
    cost_usd: Option<f64>,
    /// Initial/latest context tokens from `usage_update` (fallback if `PromptResponse.usage` absent).
    usage_base: Option<u64>,
    usage_last: Option<u64>,
    done: bool,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn request(id: i64, method: &str, params: Value) -> Out {
    Out::Send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string())
}

fn notification(method: &str, params: Value) -> Out {
    Out::Send(json!({"jsonrpc": "2.0", "method": method, "params": params}).to_string())
}

fn reply(id: &Value, result: Value) -> Out {
    Out::Send(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
}

/// Split a combined Antigravity model slug like `gemini-4-hydrogen-xhigh` into
/// `(base_model, Some(effort))`. Models without an effort suffix return `(slug, None)`.
pub fn strip_effort_suffix(slug: &str) -> (&str, Option<&str>) {
    for suffix in ["xhigh", "medium", "high", "low", "max"] {
        let needle = format!("-{suffix}");
        if let Some(base) = slug.strip_suffix(&needle) {
            if !base.is_empty() {
                return (base, Some(suffix));
            }
        }
    }
    (slug, None)
}

/// Canonicalise an ACP `thought_level` value to Orion's effort level id.
fn canonical_effort(v: &str) -> Option<String> {
    let lower = v.trim().to_ascii_lowercase();
    match lower.as_str() {
        "extra" | "extra_high" | "extra-high" => Some("xhigh".into()),
        _ => super::effort::valid_effort(&lower),
    }
}

fn parse_config_options(v: &Value) -> Vec<ConfigOption> {
    let Some(arr) = v.as_array() else {
        return vec![];
    };
    let mut out = Vec::new();
    for item in arr {
        let id = s(item, "id").to_string();
        if id.is_empty() {
            continue;
        }
        let category = s(item, "category").to_string();
        let kind = s(item, "type").to_string();
        let current_value = item.get("currentValue").cloned().unwrap_or(Value::Null);
        let mut options = Vec::new();
        if let Some(opts) = item.get("options").and_then(Value::as_array) {
            for o in opts {
                if let Some(group_opts) = o.get("options").and_then(Value::as_array) {
                    for go in group_opts {
                        push_choice(&mut options, go);
                    }
                } else {
                    push_choice(&mut options, o);
                }
            }
        }
        out.push(ConfigOption { id, category, kind, current_value, options });
    }
    out
}

fn push_choice(out: &mut Vec<ConfigChoice>, o: &Value) {
    let value = s(o, "value").trim().to_string();
    if value.is_empty() {
        return;
    }
    let name = s(o, "name").trim().to_string();
    let description = o.get("description").and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty()).map(String::from);
    out.push(ConfigChoice { value: value.clone(), name: if name.is_empty() { value } else { name }, description });
}

fn find_option<'a>(opts: &'a [ConfigOption], category: &str, fallback_ids: &[&str]) -> Option<&'a ConfigOption> {
    opts.iter()
        .find(|o| o.category.eq_ignore_ascii_case(category))
        .or_else(|| opts.iter().find(|o| fallback_ids.iter().any(|id| o.id.eq_ignore_ascii_case(id))))
}

fn is_auth_error(code: i64, msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    code == -32000 || m.contains("authentication required") || m.contains("unauthenticated") || m.contains("not signed in")
}

fn is_missing_session(code: i64, msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    code == -32002
        || super::resume::is_missing_session_error(&m)
        || (m.contains("session") && (m.contains("not found") || m.contains("unknown") || m.contains("does not exist")))
        || (m.contains("conversation") && (m.contains("not found") || m.contains("unknown") || m.contains("does not exist")))
}

fn error_info(e: &Value) -> (i64, String) {
    let code = e.get("code").and_then(Value::as_i64).unwrap_or(0);
    let msg = s(e, "message");
    let text = if msg.is_empty() { e.to_string() } else { msg.to_string() };
    (code, text)
}

fn format_auth_hint(msg: &str) -> String {
    format!("Antigravity CLI 尚未登录（{msg}）。请先在终端运行 `agy` 或 `agy acp --login` 完成登录（或配置 `GEMINI_API_KEY` 环境变量）后重试。")
}

/// Lightweight one-shot probe of `agy acp` (`initialize` + `session/new`) to
/// read the live `configOptions` (available models, default model, thinking levels, speed).
pub fn probe_acp(bin: &str) -> Result<AcpProbe, String> {
    let path = crate::proc::resolve(bin).ok_or_else(|| format!("找不到 Antigravity CLI（{bin}）"))?;
    let cwd = dirs::home_dir()
        .map(crate::proc::norm)
        .unwrap_or_else(|| crate::proc::norm(std::env::temp_dir()));
    let mut cmd = crate::proc::command(&path.to_string_lossy());
    cmd.current_dir(&cwd)
        .arg("acp")
        .env(DISABLE_AUTO_UPDATE_ENV.0, DISABLE_AUTO_UPDATE_ENV.1)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("无法启动 Antigravity ACP：{e}"))?;
    let mut stdin = child.stdin.take().ok_or("无法写入 Antigravity ACP")?;
    let stdout = child.stdout.take().ok_or("无法读取 Antigravity ACP")?;

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientInfo": {"name": "orion_code", "title": "Orion Code", "version": env!("CARGO_PKG_VERSION")},
            "clientCapabilities": {}
        }
    });
    writeln!(stdin, "{init_req}").and_then(|_| stdin.flush()).map_err(|e| format!("发送 initialize 失败：{e}"))?;

    let (tx, rx) = std::sync::mpsc::channel::<Result<Value, String>>();
    let (step_tx, step_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { continue };
            let Some(id) = v.get("id").and_then(Value::as_i64) else { continue };
            if id == 0 {
                if let Some(e) = v.get("error") {
                    let (code, msg) = error_info(e);
                    let _ = tx.send(Err(if is_auth_error(code, &msg) { format_auth_hint(&msg) } else { msg }));
                    return;
                }
                let _ = step_tx.send("init-ok".into());
            } else if id == 1 {
                if let Some(e) = v.get("error") {
                    let (code, msg) = error_info(e);
                    let _ = tx.send(Err(if is_auth_error(code, &msg) { format_auth_hint(&msg) } else { msg }));
                    return;
                }
                let _ = tx.send(Ok(v.get("result").cloned().unwrap_or(Value::Null)));
                return;
            }
        }
        let _ = tx.send(Err("Antigravity ACP 在返回模型列表前退出".into()));
    });

    let res = match step_rx.recv_timeout(Duration::from_secs(15)) {
        Ok(_) => {
            let new_req = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "session/new",
                "params": {"cwd": cwd, "mcpServers": []}
            });
            if writeln!(stdin, "{new_req}").and_then(|_| stdin.flush()).is_ok() {
                rx.recv_timeout(Duration::from_secs(20))
                    .unwrap_or_else(|_| Err("Antigravity ACP 响应超时".into()))
            } else {
                Err("发送 session/new 失败".into())
            }
        }
        Err(_) => rx.try_recv().unwrap_or_else(|_| Err("Antigravity ACP 初始化超时".into())),
    };

    if let Ok(ref v) = res {
        if let Some(sid) = v.get("sessionId").and_then(Value::as_str) {
            let close_req = json!({"jsonrpc": "2.0", "id": 2, "method": "session/close", "params": {"sessionId": sid}});
            let _ = writeln!(stdin, "{close_req}").and_then(|_| stdin.flush());
        }
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();

    let result = res?;
    let opts = parse_config_options(result.get("configOptions").unwrap_or(&Value::Null));
    let mut probe = AcpProbe::default();
    if let Some(m) = find_option(&opts, "model", &["model"]) {
        probe.default_model = m.current_value.as_str().map(str::trim).filter(|x| !x.is_empty()).map(String::from);
        probe.models = m
            .options
            .iter()
            .map(|c| ModelOption {
                id: c.value.clone(),
                label: c.name.clone(),
                desc: c.description.clone(),
                efforts: None,
                fast: None,
            })
            .collect();
    }
    if let Some(t) = find_option(&opts, "thought_level", &["thought_level", "reasoning_effort", "effort"]) {
        let levels: Vec<EffortOption> = t
            .options
            .iter()
            .filter_map(|c| {
                let id = canonical_effort(&c.value)?;
                Some(EffortOption { id, desc: c.description.clone() })
            })
            .collect();
        probe.efforts_for_default = Some(levels);
    }
    probe.has_speed = find_option(&opts, "speed", &["speed", "fast_mode", "fast"]).is_some();
    Ok(probe)
}

impl AntigravityParser {
    pub fn new(cfg: AntigravityTurn) -> Self {
        AntigravityParser {
            cfg,
            turn: crate::store::new_id(),
            phase: Phase::Init,
            session_id: None,
            cap_resume: false,
            cap_load: false,
            cap_close: false,
            cap_additional_dirs: false,
            cap_prompt_image: false,
            config_options: Vec::new(),
            pending_configs: Vec::new(),
            next_config_id: CONFIG_BASE,
            active_msg: None,
            active_thought: None,
            seg_seq: 0,
            tools: HashMap::new(),
            pending: HashMap::new(),
            prompt_started: None,
            cost_usd: None,
            usage_base: None,
            usage_last: None,
            done: false,
        }
    }

    fn additional_dirs(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for d in self.cfg.work_dirs.iter().chain(&self.cfg.read_dirs) {
            if !d.is_empty() && !out.iter().any(|x| crate::proc::same_dir(x, d)) {
                out.push(d.clone());
            }
        }
        out
    }

    fn session_params(&self, resuming_id: Option<&str>) -> Value {
        let mut p = json!({
            "cwd": self.cfg.cwd,
            "mcpServers": [],
        });
        if let Some(id) = resuming_id {
            p["sessionId"] = json!(id);
        }
        if self.cap_additional_dirs {
            let dirs = self.additional_dirs();
            if !dirs.is_empty() {
                p["additionalDirectories"] = json!(dirs);
            }
        }
        p
    }

    fn fail(&mut self, msg: String, out: &mut Vec<Out>) {
        self.done = true;
        self.phase = Phase::Done;
        out.push(Out::Item(Item::notice("error", msg)));
        let stats = TurnStats { ok: false, ..Default::default() };
        out.push(Out::Item(Item { stats: Some(stats), ..Item::new(format!("{}-turn", self.turn), "turn") }));
        out.push(Out::CloseInput);
    }

    fn emit_current_model(&self, out: &mut Vec<Out>) {
        if let Some(m) = find_option(&self.config_options, "model", &["model"]) {
            if let Some(cur) = m.current_value.as_str().map(str::trim).filter(|x| !x.is_empty()) {
                out.push(Out::Model(cur.to_string()));
            }
        }
    }

    /// Match a desired mode/model/effort/speed against current `config_options` and
    /// return `(config_id, is_boolean, desired_value)` if a `session/set_config_option` call is needed.
    fn resolve_config(&self, step: ConfigStep) -> Option<(String, bool, Value)> {
        match step {
            ConfigStep::Mode => {
                let opt = find_option(&self.config_options, "mode", &["mode"])?;
                let prefs: &[&str] = match self.cfg.access.as_str() {
                    "readonly" => &["plan"],
                    "full" => &["auto", "accept-edits"],
                    _ => &["auto", "accept-edits"],
                };
                let target = prefs.iter().find_map(|want| {
                    opt.options.iter().find(|c| c.value.eq_ignore_ascii_case(want)).map(|c| c.value.clone())
                })?;
                if opt.current_value.as_str().is_some_and(|cur| cur.eq_ignore_ascii_case(&target)) {
                    return None;
                }
                Some((opt.id.clone(), false, json!(target)))
            }
            ConfigStep::Model => {
                let want = self.cfg.model.as_deref().map(str::trim).filter(|m| !m.is_empty())?;
                let opt = find_option(&self.config_options, "model", &["model"])?;
                let (base, _) = strip_effort_suffix(want);
                let target = opt
                    .options
                    .iter()
                    .find(|c| c.value == want)
                    .or_else(|| opt.options.iter().find(|c| c.value == base))
                    .or_else(|| opt.options.iter().find(|c| c.value.eq_ignore_ascii_case(want) || c.value.eq_ignore_ascii_case(base)))
                    .map(|c| c.value.clone())
                    .unwrap_or_else(|| base.to_string());
                if opt.current_value.as_str().is_some_and(|cur| cur == target) {
                    return None;
                }
                Some((opt.id.clone(), false, json!(target)))
            }
            ConfigStep::Effort => {
                // If the user pinned a combined slug (e.g. gemini-4-neon-xhigh), respect its suffix unless effort was set explicitly.
                let from_slug = self.cfg.model.as_deref().and_then(|m| strip_effort_suffix(m.trim()).1).map(String::from);
                let want = self.cfg.effort.as_deref().or(from_slug.as_deref())?;
                let want_canon = canonical_effort(want)?;
                let opt = find_option(&self.config_options, "thought_level", &["thought_level", "reasoning_effort", "effort"])?;
                let target = opt
                    .options
                    .iter()
                    .find(|c| canonical_effort(&c.value).as_deref() == Some(want_canon.as_str()))
                    .map(|c| c.value.clone())?;
                if opt.current_value.as_str().is_some_and(|cur| cur.eq_ignore_ascii_case(&target)) {
                    return None;
                }
                Some((opt.id.clone(), false, json!(target)))
            }
            ConfigStep::Speed => {
                let want = self.cfg.fast?;
                let opt = find_option(&self.config_options, "speed", &["speed", "fast_mode", "fast"])?;
                if opt.kind == "boolean" {
                    if opt.current_value.as_bool() == Some(want) {
                        return None;
                    }
                    return Some((opt.id.clone(), true, json!(want)));
                }
                // Select speed option: ACP spec orders values slowest -> fastest.
                let choice = if want { opt.options.last() } else { opt.options.first() }?;
                if opt.current_value.as_str() == Some(choice.value.as_str()) {
                    return None;
                }
                Some((opt.id.clone(), false, json!(choice.value)))
            }
        }
    }

    fn advance_config_or_prompt(&mut self, out: &mut Vec<Out>) {
        let Some(sid) = self.session_id.clone() else {
            self.fail("Antigravity ACP 没有返回会话 id".into(), out);
            return;
        };
        while let Some(step) = self.pending_configs.first().copied() {
            self.pending_configs.remove(0);
            if let Some((config_id, is_bool, value)) = self.resolve_config(step) {
                self.phase = Phase::Configuring;
                let id = self.next_config_id;
                self.next_config_id += 1;
                let mut params = json!({
                    "sessionId": sid,
                    "configId": config_id,
                    "value": value,
                });
                if is_bool {
                    params["type"] = json!("boolean");
                }
                out.push(request(id, "session/set_config_option", params));
                return;
            }
        }
        // All config options applied; send the prompt!
        self.phase = Phase::Prompting;
        self.prompt_started = Some(Instant::now());
        let mut blocks = vec![json!({"type": "text", "text": self.cfg.prompt})];
        if self.cap_prompt_image {
            for img_path in &self.cfg.images {
                if let Ok(meta) = std::fs::metadata(img_path) {
                    if meta.len() <= MAX_INLINE_IMAGE {
                        if let Ok(bytes) = std::fs::read(img_path) {
                            let mime = super::attach::mime_of(img_path);
                            if mime.starts_with("image/") {
                                blocks.push(json!({
                                    "type": "image",
                                    "mimeType": mime,
                                    "data": super::attach::encode_b64(&bytes),
                                }));
                            }
                        }
                    }
                }
            }
        }
        out.push(request(PROMPT, "session/prompt", json!({"sessionId": sid, "prompt": blocks})));
    }

    fn response(&mut self, v: &Value, out: &mut Vec<Out>) {
        let id = v.get("id").and_then(Value::as_i64).unwrap_or(-1);
        if id == CLOSE {
            return;
        }
        if let Some(e) = v.get("error") {
            let (code, msg) = error_info(e);
            if is_auth_error(code, &msg) {
                self.fail(format_auth_hint(&msg), out);
                return;
            }
            if id == SESSION && self.cfg.session_id.is_some() && is_missing_session(code, &msg) {
                out.push(Out::ResumeMissing);
                self.fail(format!("续接 Antigravity 会话失败: {msg}"), out);
                return;
            }
            if id >= CONFIG_BASE && id < PROMPT {
                // Non-fatal config override error: warn and proceed with the prompt.
                out.push(Out::Item(Item::notice("warn", format!("Antigravity 配置切换未生效: {msg}"))));
                self.advance_config_or_prompt(out);
                return;
            }
            let what = match id {
                INIT => "初始化 Antigravity ACP 失败",
                SESSION if self.cfg.session_id.is_some() => "续接 Antigravity 会话失败",
                SESSION => "创建 Antigravity 会话失败",
                PROMPT => "Antigravity 执行本轮对话失败",
                _ => "Antigravity ACP 请求失败",
            };
            self.fail(format!("{what}: {msg}"), out);
            return;
        }

        let result = v.get("result").cloned().unwrap_or(Value::Null);
        match id {
            INIT => {
                let caps = result.get("agentCapabilities").unwrap_or(&Value::Null);
                self.cap_load = caps.get("loadSession").and_then(Value::as_bool).unwrap_or(false);
                self.cap_resume = caps.pointer("/sessionCapabilities/resume").is_some_and(|x| !x.is_null());
                self.cap_close = caps.pointer("/sessionCapabilities/close").is_some_and(|x| !x.is_null());
                self.cap_additional_dirs = caps.pointer("/sessionCapabilities/additionalDirectories").is_some_and(|x| !x.is_null());
                self.cap_prompt_image = caps.pointer("/promptCapabilities/image").and_then(Value::as_bool).unwrap_or(false);
                self.phase = Phase::Session;
                if let Some(existing) = self.cfg.session_id.clone() {
                    if self.cap_resume {
                        out.push(request(SESSION, "session/resume", self.session_params(Some(&existing))));
                    } else if self.cap_load {
                        out.push(request(SESSION, "session/load", self.session_params(Some(&existing))));
                    } else {
                        out.push(Out::Item(Item::notice("warn", "当前 Antigravity ACP 版本不支持续接旧会话，已开始新会话")));
                        out.push(request(SESSION, "session/new", self.session_params(None)));
                    }
                } else {
                    out.push(request(SESSION, "session/new", self.session_params(None)));
                }
            }
            SESSION => {
                let sid = result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .or_else(|| self.cfg.session_id.clone());
                let Some(sid) = sid else {
                    self.fail("Antigravity ACP 没有返回会话 id".into(), out);
                    return;
                };
                self.session_id = Some(sid.clone());
                out.push(Out::SessionId(sid));
                if let Some(co) = result.get("configOptions") {
                    self.config_options = parse_config_options(co);
                }
                self.emit_current_model(out);
                self.pending_configs = vec![ConfigStep::Mode, ConfigStep::Model, ConfigStep::Effort, ConfigStep::Speed];
                self.advance_config_or_prompt(out);
            }
            x if x >= CONFIG_BASE && x < PROMPT => {
                if let Some(co) = result.get("configOptions") {
                    self.config_options = parse_config_options(co);
                    self.emit_current_model(out);
                }
                self.advance_config_or_prompt(out);
            }
            PROMPT => {
                self.done = true;
                self.phase = Phase::Done;
                let stop_reason = s(&result, "stopReason");
                let ok = !matches!(stop_reason, "refusal" | "cancelled" | "error");
                if stop_reason == "refusal" {
                    out.push(Out::Item(Item::notice("warn", "Antigravity 拒绝继续执行本轮请求")));
                } else if stop_reason == "max_tokens" {
                    out.push(Out::Item(Item::notice("warn", "已达到单轮最大 Token 上限")));
                }
                let duration_ms = self.prompt_started.map(|t| t.elapsed().as_millis() as u64);
                let (in_tok, out_tok) = extract_prompt_usage(&result, self.usage_base, self.usage_last);
                let stats = TurnStats {
                    ok,
                    duration_ms,
                    cost_usd: self.cost_usd,
                    input_tokens: in_tok,
                    output_tokens: out_tok,
                };
                out.push(Out::Stats(stats.clone()));
                out.push(Out::Item(Item { stats: Some(stats), ..Item::new(format!("{}-turn", self.turn), "turn") }));
                if self.cap_close {
                    if let Some(sid) = &self.session_id {
                        out.push(request(CLOSE, "session/close", json!({"sessionId": sid})));
                    }
                }
                out.push(Out::CloseInput);
            }
            _ => {}
        }
    }

    fn flush_text_segments(&mut self) {
        self.active_msg = None;
        self.active_thought = None;
    }

    fn append_chunk(&mut self, kind: &str, update: &Value, out: &mut Vec<Out>) {
        let delta = extract_chunk_text(update);
        if delta.is_empty() {
            return;
        }
        let msg_key = s(update, "messageId").to_string();
        let slot = if kind == "assistant" {
            self.active_thought = None;
            &mut self.active_msg
        } else {
            self.active_msg = None;
            &mut self.active_thought
        };
        let same = slot.as_ref().is_some_and(|(_, k, _)| msg_key.is_empty() || k == &msg_key || k.is_empty());
        if !same {
            self.seg_seq += 1;
            let id = format!("{}-{}-{}", self.turn, kind, self.seg_seq);
            *slot = Some((id, msg_key, String::new()));
        }
        let (id, _, buf) = slot.as_mut().unwrap();
        buf.push_str(&delta);
        out.push(Out::Item(Item::text(id.clone(), kind, buf.clone())));
    }

    fn handle_tool_update(&mut self, update: &Value, is_new: bool, out: &mut Vec<Out>) {
        let call_id = s(update, "toolCallId").to_string();
        if call_id.is_empty() {
            return;
        }
        self.flush_text_segments();

        let item_id = format!("{}-tool-{}", self.turn, call_id);
        let state = self.tools.entry(call_id).or_insert_with(|| ToolState {
            item_id,
            status: "running".into(),
            ..Default::default()
        });

        let name = s(update, "name");
        if !name.is_empty() {
            state.name = name.to_string();
        }
        let kind = s(update, "kind");
        if !kind.is_empty() {
            state.kind = kind.to_string();
        }
        let title = s(update, "title");
        if !title.is_empty() {
            state.title = title.to_string();
        }
        if let Some(raw_in) = update.get("rawInput").filter(|v| !v.is_null()) {
            state.raw_input = raw_in.clone();
        }
        if let Some(raw_out) = update.get("rawOutput").filter(|v| !v.is_null()) {
            state.raw_output = Some(match raw_out {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            });
        }
        let status = s(update, "status");
        if !status.is_empty() {
            state.status = map_tool_status(status).to_string();
        } else if is_new && state.status.is_empty() {
            state.status = "running".into();
        }
        if let Some(locs) = update.get("locations").and_then(Value::as_array) {
            let mut next = Vec::new();
            for l in locs {
                let p = s(l, "path");
                if !p.is_empty() {
                    let abs = abs_path(&self.cfg.cwd, p);
                    if !next.contains(&abs) {
                        next.push(abs);
                    }
                }
            }
            if !next.is_empty() {
                state.locations = next;
            }
        }
        if let Some(contents) = update.get("content").and_then(Value::as_array) {
            let mut texts = Vec::new();
            let mut diffs = Vec::new();
            for c in contents {
                match s(c, "type") {
                    "diff" => {
                        let p = s(c, "path");
                        if !p.is_empty() {
                            let abs = abs_path(&self.cfg.cwd, p);
                            let old_t = c.get("oldText").and_then(Value::as_str).map(String::from);
                            let new_t = s(c, "newText").to_string();
                            diffs.push((abs, old_t, new_t));
                        }
                    }
                    "content" => {
                        if let Some(inner) = c.get("content") {
                            let t = s(inner, "text");
                            if !t.is_empty() {
                                texts.push(t.to_string());
                            }
                        }
                    }
                    "text" => {
                        let t = s(c, "text");
                        if !t.is_empty() {
                            texts.push(t.to_string());
                        }
                    }
                    _ => {}
                }
            }
            if !texts.is_empty() {
                state.text_outputs = texts;
            }
            if !diffs.is_empty() {
                state.diffs = diffs;
            }
        }

        // Convert ToolState into Orion's canonical ToolCall representation.
        let (tool_name, tool_title, input, files) = build_orion_tool(&self.cfg.cwd, state);
        let output = if !state.text_outputs.is_empty() {
            Some(clip(&state.text_outputs.join("\n"), MAX_OUTPUT))
        } else {
            state.raw_output.as_deref().filter(|o| !o.is_empty()).map(|o| clip(o, MAX_OUTPUT))
        };

        if state.status == "ok" && !state.touched {
            let touches = collect_touches(state, &files);
            if !touches.is_empty() {
                state.touched = true;
                out.push(Out::Touch(touches));
            }
        }

        let item = Item {
            tool: Some(ToolCall {
                name: tool_name,
                title: tool_title,
                input: clip_value(&input, MAX_OUTPUT),
                output,
                status: state.status.clone(),
                files,
            }),
            ..Item::new(state.item_id.clone(), "tool")
        };
        out.push(Out::Item(item));
    }

    fn notification(&mut self, method: &str, p: &Value, out: &mut Vec<Out>) {
        if method != "session/update" {
            return;
        }
        // Ignore history replay notifications arriving during `session/load`.
        if self.phase == Phase::Session {
            return;
        }
        let Some(update) = p.get("update") else {
            return;
        };
        match s(update, "sessionUpdate") {
            "agent_message_chunk" => self.append_chunk("assistant", update, out),
            "agent_thought_chunk" => self.append_chunk("reasoning", update, out),
            "tool_call" => self.handle_tool_update(update, true, out),
            "tool_call_update" => self.handle_tool_update(update, false, out),
            "plan" | "plan_update" => {
                self.flush_text_segments();
                let steps: Vec<Value> = update
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|st| {
                                let status = s(st, "status");
                                json!({
                                    "text": s(st, "content"),
                                    "completed": status == "completed",
                                    "status": if status == "in_progress" || status == "inProgress" { "in_progress" } else { status },
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !steps.is_empty() {
                    out.push(Out::Item(Item {
                        tool: Some(ToolCall {
                            name: "TodoWrite".into(),
                            title: "更新任务列表".into(),
                            input: Value::Array(steps),
                            output: None,
                            status: "ok".into(),
                            files: vec![],
                        }),
                        ..Item::new(format!("{}-plan", self.turn), "tool")
                    }));
                }
            }
            "config_option_update" => {
                if let Some(co) = update.get("configOptions") {
                    self.config_options = parse_config_options(co);
                    self.emit_current_model(out);
                }
            }
            "usage_update" => {
                if let Some(used) = update.get("used").and_then(Value::as_u64) {
                    if self.usage_base.is_none() {
                        self.usage_base = Some(used);
                    }
                    self.usage_last = Some(used);
                }
                if let Some(cost) = update.get("cost") {
                    let currency = s(cost, "currency");
                    if currency.eq_ignore_ascii_case("USD") {
                        if let Some(amount) = cost.get("amount").and_then(Value::as_f64) {
                            self.cost_usd = Some(amount);
                        }
                    }
                }
            }
            "notice" => {
                let sev = match s(update, "severity") {
                    "error" => "error",
                    "warning" | "warn" => "warn",
                    _ => "info",
                };
                let title = s(update, "title");
                let desc = s(update, "description");
                let text = match (title.is_empty(), desc.is_empty()) {
                    (false, false) => format!("{title}\n{desc}"),
                    (false, true) => title.to_string(),
                    (true, false) => desc.to_string(),
                    (true, true) => return,
                };
                out.push(Out::Item(Item::notice(sev, text)));
            }
            _ => {}
        }
    }

    fn server_request(&mut self, id: &Value, method: &str, p: &Value, out: &mut Vec<Out>) {
        match method {
            "elicitation/create" => self.handle_elicitation(id, p, out),
            "session/request_permission" => self.handle_permission(id, p, out),
            _ => out.push(Out::Send(
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32601, "message": format!("{method} is not supported by this client")}
                })
                .to_string(),
            )),
        }
    }

    fn handle_elicitation(&mut self, id: &Value, p: &Value, out: &mut Vec<Out>) {
        let mode = s(p, "mode");
        if mode != "form" && !mode.is_empty() {
            out.push(reply(id, json!({"action": "decline"})));
            return;
        }
        let message = s(p, "message");
        let props = p.pointer("/requestedSchema/properties").and_then(Value::as_object);
        let required: HashSet<&str> = p
            .pointer("/requestedSchema/required")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut asks = Vec::new();
        let mut fields = Vec::new();
        if let Some(props) = props {
            for (key, schema) in props {
                let optional = !required.contains(key.as_str());
                let (ask, field) = schema_to_ask(key, schema, message, props.len() == 1, optional);
                asks.push(ask);
                fields.push(field);
            }
        }
        if asks.is_empty() {
            asks.push(Ask {
                id: "answer".into(),
                header: String::new(),
                question: if message.is_empty() { "请输入回答".into() } else { message.to_string() },
                options: vec![],
                multi_select: false,
                other: true,
                secret: false,
                optional: false,
            });
            fields.push(FieldSchema { key: "answer".into(), kind: "string".into(), label_to_value: HashMap::new() });
        }
        self.flush_text_segments();
        let req_key = id.as_str().map(String::from).unwrap_or_else(|| id.to_string());
        let item = Item {
            question: Some(Question {
                request_id: req_key.clone(),
                questions: asks,
                status: "pending".into(),
                answers: None,
                asynchronous: false,
            }),
            ..Item::new(format!("{}-q-{}", self.turn, req_key), "question")
        };
        out.push(Out::Item(item.clone()));
        self.pending.insert(req_key, PendingAsk::Elicitation { raw_id: id.clone(), fields, item });
        out.push(Out::Waiting(true));
    }

    fn handle_permission(&mut self, id: &Value, p: &Value, out: &mut Vec<Out>) {
        let options = p.get("options").and_then(Value::as_array).cloned().unwrap_or_default();
        let tc = p.get("toolCall").unwrap_or(&Value::Null);
        if is_interactive_question(tc, &options) {
            self.flush_text_segments();
            let title = s(tc, "title");
            let mut ask_opts = Vec::new();
            let mut option_ids = HashMap::new();
            for o in &options {
                let oid = s(o, "optionId").to_string();
                let label = s(o, "name").trim().to_string();
                let label = if label.is_empty() { oid.clone() } else { label };
                if oid.is_empty() {
                    continue;
                }
                option_ids.insert(label.clone(), oid);
                ask_opts.push(AskOption { label, description: String::new() });
            }
            let req_key = id.as_str().map(String::from).unwrap_or_else(|| id.to_string());
            let item = Item {
                question: Some(Question {
                    request_id: req_key.clone(),
                    questions: vec![Ask {
                        id: "0".into(),
                        header: String::new(),
                        question: if title.is_empty() { "请选择一个选项".into() } else { title.to_string() },
                        options: ask_opts,
                        multi_select: false,
                        other: false,
                        secret: false,
                        optional: false,
                    }],
                    status: "pending".into(),
                    answers: None,
                    asynchronous: false,
                }),
                ..Item::new(format!("{}-q-{}", self.turn, req_key), "question")
            };
            out.push(Out::Item(item.clone()));
            self.pending.insert(req_key, PendingAsk::PermissionQuestion { raw_id: id.clone(), option_ids, item });
            out.push(Out::Waiting(true));
            return;
        }

        // Standard tool execution permission request: auto-decide according to Orion's access tier.
        let allow = self.should_allow_permission(tc);
        let chosen = pick_permission_option(&options, allow);
        let response = match chosen {
            Some(oid) => json!({"outcome": {"outcome": "selected", "optionId": oid}}),
            None => json!({"outcome": {"outcome": "cancelled"}}),
        };
        out.push(reply(id, response));
    }

    fn should_allow_permission(&self, tc: &Value) -> bool {
        if self.cfg.access == "full" {
            return true;
        }
        let call_id = s(tc, "toolCallId");
        let kind = {
            let k = s(tc, "kind");
            if !k.is_empty() {
                k.to_string()
            } else {
                self.tools.get(call_id).map(|t| t.kind.clone()).unwrap_or_default()
            }
        };
        let locations: Vec<String> = tc
            .get("locations")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|l| abs_path(&self.cfg.cwd, s(l, "path"))).filter(|p| !p.is_empty()).collect())
            .filter(|v: &Vec<String>| !v.is_empty())
            .or_else(|| self.tools.get(call_id).map(|t| t.locations.clone()))
            .unwrap_or_default();

        match kind.as_str() {
            "read" | "search" => true,
            "edit" | "delete" | "move" if self.cfg.access == "edit" => {
                // Allow edits inside cwd or any workspace member folder.
                locations.is_empty()
                    || locations.iter().all(|p| {
                        crate::proc::inside(p, &self.cfg.cwd)
                            || self.cfg.work_dirs.iter().any(|w| crate::proc::inside(p, w))
                    })
            }
            _ => false,
        }
    }

    fn close_question(&mut self, key: &str, status: &str, answers: Option<Answers>) -> Option<Item> {
        let pending = self.pending.remove(key)?;
        let mut item = match pending {
            PendingAsk::Elicitation { item, .. } | PendingAsk::PermissionQuestion { item, .. } => item,
        };
        if let Some(q) = item.question.as_mut() {
            q.status = status.into();
            q.answers = answers;
        }
        Some(item)
    }
}

impl Parser for AntigravityParser {
    fn start(&mut self) -> Vec<Out> {
        vec![request(
            INIT,
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientInfo": {"name": "orion_code", "title": "Orion Code", "version": env!("CARGO_PKG_VERSION")},
                "clientCapabilities": {
                    "elicitation": {"form": {}}
                }
            }),
        )]
    }

    fn feed(&mut self, line: &str) -> Vec<Out> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![];
        };
        let mut out = Vec::new();
        let method = s(&v, "method").to_string();
        let params = v.get("params").cloned().unwrap_or(Value::Null);
        match (v.get("id"), method.is_empty()) {
            (Some(id), false) => {
                let id = id.clone();
                self.server_request(&id, &method, &params, &mut out);
            }
            (None, false) => self.notification(&method, &params, &mut out),
            (Some(_), true) => self.response(&v, &mut out),
            (None, true) => {}
        }
        out
    }

    fn answer(&mut self, request_id: &str, answers: Answers) -> Vec<Out> {
        let Some(pending) = self.pending.remove(request_id) else {
            return vec![];
        };
        let (send_out, mut item) = match pending {
            PendingAsk::Elicitation { raw_id, fields, item } => {
                let mut content = serde_json::Map::new();
                for f in &fields {
                    if let Some(vals) = answers.get(&f.key).filter(|a| !a.is_empty()) {
                        let mapped: Vec<String> = vals
                            .iter()
                            .map(|v| f.label_to_value.get(v).cloned().unwrap_or_else(|| v.clone()))
                            .collect();
                        let val = match f.kind.as_str() {
                            "array" => Value::Array(mapped.into_iter().map(Value::String).collect()),
                            "boolean" => {
                                let first = mapped[0].to_ascii_lowercase();
                                json!(matches!(first.as_str(), "true" | "yes" | "是" | "1"))
                            }
                            "integer" => mapped[0].parse::<i64>().map(|n| json!(n)).unwrap_or_else(|_| json!(mapped[0])),
                            "number" => mapped[0].parse::<f64>().map(|n| json!(n)).unwrap_or_else(|_| json!(mapped[0])),
                            _ => json!(mapped.join(", ")),
                        };
                        content.insert(f.key.clone(), val);
                    }
                }
                (reply(&raw_id, json!({"action": "accept", "content": Value::Object(content)})), item)
            }
            PendingAsk::PermissionQuestion { raw_id, option_ids, item } => {
                let picked = answers
                    .get("0")
                    .and_then(|v| v.first())
                    .and_then(|label| option_ids.get(label).cloned())
                    .or_else(|| answers.values().flatten().find_map(|label| option_ids.get(label).cloned()));
                let res = match picked {
                    Some(oid) => json!({"outcome": {"outcome": "selected", "optionId": oid}}),
                    None => json!({"outcome": {"outcome": "cancelled"}}),
                };
                (reply(&raw_id, res), item)
            }
        };
        if let Some(q) = item.question.as_mut() {
            q.status = "answered".into();
            q.answers = Some(answers);
        }
        vec![send_out, Out::Item(item), Out::Waiting(!self.pending.is_empty())]
    }

    fn cancel(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        for (_, pending) in self.pending.drain() {
            let (resp, mut item) = match pending {
                PendingAsk::Elicitation { raw_id, item, .. } => (reply(&raw_id, json!({"action": "cancel"})), item),
                PendingAsk::PermissionQuestion { raw_id, item, .. } => (reply(&raw_id, json!({"outcome": {"outcome": "cancelled"}})), item),
            };
            if let Some(q) = item.question.as_mut() {
                q.status = "cancelled".into();
            }
            out.push(resp);
            out.push(Out::Item(item));
        }
        if let Some(sid) = &self.session_id {
            out.push(notification("session/cancel", json!({"sessionId": sid})));
        }
        out
    }

    fn finish(&mut self, cancelled: bool) -> Vec<Out> {
        let open_q: Vec<String> = self.pending.keys().cloned().collect();
        let mut out: Vec<Out> = open_q.iter().filter_map(|k| self.close_question(k, "cancelled", None)).map(Out::Item).collect();
        for (_, state) in self.tools.drain() {
            if state.status == "running" {
                let (name, title, input, files) = build_orion_tool(&self.cfg.cwd, &state);
                out.push(Out::Item(Item {
                    tool: Some(ToolCall {
                        name,
                        title,
                        input: clip_value(&input, MAX_OUTPUT),
                        output: state.raw_output.map(|o| clip(&o, MAX_OUTPUT)),
                        status: if cancelled { "cancelled" } else { "error" }.into(),
                        files,
                    }),
                    ..Item::new(state.item_id, "tool")
                }));
            }
        }
        out
    }

    fn completed(&self) -> bool {
        self.done
    }
}

fn extract_chunk_text(update: &Value) -> String {
    if let Some(c) = update.get("content") {
        if let Some(t) = c.get("text").and_then(Value::as_str) {
            return t.to_string();
        }
        if let Some(arr) = c.as_array() {
            return arr
                .iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("");
        }
    }
    s(update, "text").to_string()
}

fn map_tool_status(st: &str) -> &'static str {
    match st {
        "pending" | "in_progress" | "inProgress" | "running" => "running",
        "completed" | "ok" | "done" => "ok",
        "cancelled" | "canceled" => "cancelled",
        _ => "error",
    }
}

fn build_orion_tool(cwd: &str, st: &ToolState) -> (String, String, Value, Vec<String>) {
    // Inline diff content maps directly to Orion's Edit/Write/MultiEdit InlineEdit renderer.
    if !st.diffs.is_empty() {
        let files: Vec<String> = st.diffs.iter().map(|(p, _, _)| p.clone()).collect();
        let first_path = files[0].clone();
        let title = if !st.title.is_empty() {
            st.title.clone()
        } else {
            files.iter().map(|f| f.rsplit('/').next().unwrap_or(f)).collect::<Vec<_>>().join(", ")
        };
        if st.diffs.len() == 1 {
            let (path, old_t, new_t) = &st.diffs[0];
            return match old_t {
                None => ("Write".into(), title, json!({"file_path": path, "content": new_t}), files),
                Some(old) => ("Edit".into(), title, json!({"file_path": path, "old_string": old, "new_string": new_t}), files),
            };
        }
        let edits: Vec<Value> = st
            .diffs
            .iter()
            .map(|(path, old_t, new_t)| json!({"file_path": path, "old_string": old_t.as_deref().unwrap_or(""), "new_string": new_t}))
            .collect();
        return ("MultiEdit".into(), if title.is_empty() { first_path } else { title }, json!({"file_path": files[0], "edits": edits}), files);
    }

    let raw_name = st.name.as_str();
    let kind = st.kind.as_str();
    let files = st.locations.clone();
    let title = if !st.title.is_empty() {
        st.title.clone()
    } else if !files.is_empty() {
        files[0].clone()
    } else {
        raw_name.to_string()
    };

    if kind == "execute" || matches!(raw_name, "run_command" | "bash" | "shell" | "execute") {
        let cmd = st
            .raw_input
            .get("CommandLine")
            .or_else(|| st.raw_input.get("command"))
            .or_else(|| st.raw_input.get("cmd"))
            .and_then(Value::as_str)
            .unwrap_or(&title);
        return ("Shell".into(), cmd.lines().next().unwrap_or(cmd).to_string(), json!({"command": cmd}), vec![]);
    }
    if kind == "edit" || kind == "delete" || kind == "move" || matches!(raw_name, "write_to_file" | "replace_file_content" | "multi_replace_file_content") {
        let path_from_input = st
            .raw_input
            .get("TargetFile")
            .or_else(|| st.raw_input.get("file_path"))
            .or_else(|| st.raw_input.get("path"))
            .and_then(Value::as_str)
            .map(|p| abs_path(cwd, p));
        let mut all_files = files;
        if let Some(p) = path_from_input {
            if !all_files.contains(&p) {
                all_files.push(p);
            }
        }
        if raw_name == "write_to_file" {
            if let Some(content) = st.raw_input.get("CodeContent").and_then(Value::as_str) {
                return ("Write".into(), title, json!({"file_path": all_files.first().cloned().unwrap_or_default(), "content": content}), all_files);
            }
        }
        if raw_name == "replace_file_content" {
            if let (Some(old), Some(new)) = (st.raw_input.get("TargetContent").and_then(Value::as_str), st.raw_input.get("ReplacementContent").and_then(Value::as_str)) {
                return ("Edit".into(), title, json!({"file_path": all_files.first().cloned().unwrap_or_default(), "old_string": old, "new_string": new}), all_files);
            }
        }
        return ("Edit".into(), title, st.raw_input.clone(), all_files);
    }
    if kind == "read" || matches!(raw_name, "view_file" | "read_file") {
        return ("Read".into(), title, st.raw_input.clone(), files);
    }
    if kind == "search" || matches!(raw_name, "grep_search" | "find_by_name" | "list_dir") {
        let name = if raw_name.contains("find") || raw_name.contains("glob") { "Glob" } else { "Grep" };
        return (name.into(), title, st.raw_input.clone(), vec![]);
    }
    if kind == "fetch" || matches!(raw_name, "read_url_content" | "web_fetch") {
        return ("WebFetch".into(), title, st.raw_input.clone(), vec![]);
    }
    if raw_name.contains("search_web") || raw_name.contains("google_search") {
        return ("WebSearch".into(), title, st.raw_input.clone(), vec![]);
    }
    let display = if !raw_name.is_empty() { raw_name.to_string() } else if !kind.is_empty() { kind.to_string() } else { "Tool".into() };
    (display, title, st.raw_input.clone(), files)
}

fn collect_touches(st: &ToolState, files: &[String]) -> Vec<(String, String)> {
    if !st.diffs.is_empty() {
        return st
            .diffs
            .iter()
            .map(|(p, old_t, _)| (p.clone(), if old_t.is_none() { "write" } else { "edit" }.to_string()))
            .collect();
    }
    let kind = match st.kind.as_str() {
        "delete" => Some("delete"),
        "edit" | "move" => Some("edit"),
        _ => match st.name.as_str() {
            "write_to_file" => Some("write"),
            "replace_file_content" | "multi_replace_file_content" => Some("edit"),
            _ => None,
        },
    };
    let Some(k) = kind else {
        return vec![];
    };
    files.iter().map(|p| (p.clone(), k.to_string())).collect()
}

fn extract_prompt_usage(result: &Value, usage_base: Option<u64>, usage_last: Option<u64>) -> (u64, u64) {
    if let Some(u) = result.get("usage") {
        let pick = |a: &str, b: &str| u.get(a).or_else(|| u.get(b)).and_then(Value::as_u64).unwrap_or(0);
        let input = pick("inputTokens", "input_tokens") + pick("cachedReadTokens", "cache_read_tokens") + pick("cachedWriteTokens", "cache_write_tokens");
        let output = pick("outputTokens", "output_tokens") + pick("thoughtTokens", "thinking_tokens");
        if input > 0 || output > 0 {
            return (input, output);
        }
    }
    if let (Some(base), Some(last)) = (usage_base, usage_last) {
        let delta = last.saturating_sub(base);
        if delta > 0 {
            return (delta, 0);
        }
    }
    (0, 0)
}

fn schema_to_ask(key: &str, schema: &Value, fallback_msg: &str, single_field: bool, optional: bool) -> (Ask, FieldSchema) {
    let kind = s(schema, "type").to_string();
    let title = s(schema, "title");
    let desc = s(schema, "description");
    let header = if !title.is_empty() { title.to_string() } else if !single_field { key.to_string() } else { String::new() };
    let question = if !desc.is_empty() {
        desc.to_string()
    } else if !title.is_empty() {
        title.to_string()
    } else if !fallback_msg.is_empty() {
        fallback_msg.to_string()
    } else {
        key.to_string()
    };

    let mut options = Vec::new();
    let mut label_to_value = HashMap::new();
    let mut multi_select = false;

    let collect_enum = |arr: &[Value], opts: &mut Vec<AskOption>, map: &mut HashMap<String, String>| {
        for v in arr {
            if let Some(s_val) = v.as_str() {
                opts.push(AskOption { label: s_val.to_string(), description: String::new() });
                map.insert(s_val.to_string(), s_val.to_string());
            }
        }
    };
    let collect_one_of = |arr: &[Value], opts: &mut Vec<AskOption>, map: &mut HashMap<String, String>| {
        for entry in arr {
            let val = entry.get("const").and_then(Value::as_str).or_else(|| entry.get("enum").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str));
            let Some(val) = val else { continue };
            let lbl = s(entry, "title");
            let lbl = if lbl.is_empty() { val } else { lbl };
            let d = s(entry, "description").to_string();
            opts.push(AskOption { label: lbl.to_string(), description: d });
            map.insert(lbl.to_string(), val.to_string());
        }
    };

    if kind == "array" {
        multi_select = true;
        if let Some(items) = schema.get("items") {
            if let Some(arr) = items.get("anyOf").or_else(|| items.get("oneOf")).and_then(Value::as_array) {
                collect_one_of(arr, &mut options, &mut label_to_value);
            } else if let Some(arr) = items.get("enum").and_then(Value::as_array) {
                collect_enum(arr, &mut options, &mut label_to_value);
            }
        }
    } else if kind == "boolean" {
        options.push(AskOption { label: "是".into(), description: String::new() });
        options.push(AskOption { label: "否".into(), description: String::new() });
        label_to_value.insert("是".into(), "true".into());
        label_to_value.insert("否".into(), "false".into());
    } else if let Some(arr) = schema.get("oneOf").or_else(|| schema.get("anyOf")).and_then(Value::as_array) {
        collect_one_of(arr, &mut options, &mut label_to_value);
    } else if let Some(arr) = schema.get("enum").and_then(Value::as_array) {
        collect_enum(arr, &mut options, &mut label_to_value);
    }

    let other = options.is_empty() || (kind == "string" && schema.get("enum").is_none() && schema.get("oneOf").is_none() && schema.get("anyOf").is_none());
    let ask = Ask {
        id: key.to_string(),
        header,
        question,
        options,
        multi_select,
        other,
        secret: false,
        optional,
    };
    let field = FieldSchema {
        key: key.to_string(),
        kind: if kind.is_empty() { "string".into() } else { kind },
        label_to_value,
    };
    (ask, field)
}

/// Detect legacy `agy acp` `ask_question` prompts emitted via `session/request_permission`
/// (e.g. `toolCallId` starting with `interaction_` or non-standard multi-choice options).
fn is_interactive_question(tc: &Value, options: &[Value]) -> bool {
    if options.is_empty() {
        return false;
    }
    let call_id = s(tc, "toolCallId");
    if call_id.starts_with("interaction_") {
        return true;
    }
    let has_reject = options.iter().any(|o| matches!(s(o, "kind"), "reject_once" | "reject_always"));
    let all_numeric_ids = options.len() >= 2 && options.iter().all(|o| s(o, "optionId").chars().all(|c| c.is_ascii_digit()));
    all_numeric_ids && !has_reject
}

fn pick_permission_option(options: &[Value], allow: bool) -> Option<String> {
    let want: &[&str] = if allow { &["allow_once", "allow_always"] } else { &["reject_once", "reject_always"] };
    for k in want {
        if let Some(o) = options.iter().find(|o| s(o, "kind") == *k) {
            let oid = s(o, "optionId");
            if !oid.is_empty() {
                return Some(oid.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(o: &[Out]) -> Vec<Value> {
        o.iter().filter_map(|x| if let Out::Send(l) = x { serde_json::from_str(l).ok() } else { None }).collect()
    }

    fn cfg() -> AntigravityTurn {
        AntigravityTurn {
            cwd: "/ws".into(),
            prompt: "fix bug".into(),
            images: vec![],
            session_id: None,
            model: Some("gemini-4-hydrogen".into()),
            effort: Some("high".into()),
            fast: Some(false),
            access: "edit".into(),
            work_dirs: vec!["/repo-a".into()],
            read_dirs: vec!["/skills".into()],
        }
    }

    #[test]
    fn splits_combined_model_slugs() {
        assert_eq!(strip_effort_suffix("gemini-4-neon-xhigh"), ("gemini-4-neon", Some("xhigh")));
        assert_eq!(strip_effort_suffix("gemini-4-carbon-medium"), ("gemini-4-carbon", Some("medium")));
        assert_eq!(strip_effort_suffix("gemini-pro-orchestrator"), ("gemini-pro-orchestrator", None));
    }

    #[test]
    fn full_acp_handshake_config_streaming_and_completion() {
        let mut p = AntigravityParser::new(cfg());
        let s0 = sent(&p.start());
        assert_eq!(s0[0]["method"], "initialize");
        assert_eq!(s0[0]["params"]["protocolVersion"], 1);
        assert!(s0[0].pointer("/params/clientCapabilities/elicitation/form").is_some());

        let o = p.feed(r#"{"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true},"sessionCapabilities":{"resume":{},"close":{},"additionalDirectories":{}}}}}"#);
        let s1 = sent(&o);
        assert_eq!(s1[0]["method"], "session/new");
        assert_eq!(s1[0]["params"]["cwd"], "/ws");
        assert_eq!(s1[0]["params"]["additionalDirectories"], json!(["/repo-a", "/skills"]));

        // session/new returns configOptions with different mode/model/thought_level
        let o = p.feed(r#"{"jsonrpc":"2.0","id":1,"result":{"sessionId":"conv-1","configOptions":[
            {"id":"mode","category":"mode","type":"select","currentValue":"default","options":[{"value":"default","name":"Default"},{"value":"accept-edits","name":"Accept Edits"},{"value":"plan","name":"Plan"}]},
            {"id":"model","category":"model","type":"select","currentValue":"gemini-4-argon","options":[{"value":"gemini-4-argon","name":"Argon"},{"value":"gemini-4-hydrogen","name":"Hydrogen"}]},
            {"id":"thought_level","category":"thought_level","type":"select","currentValue":"medium","options":[{"value":"low","name":"Low"},{"value":"medium","name":"Medium"},{"value":"high","name":"High"}]}
        ]}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::SessionId(id) if id == "conv-1")));
        assert!(o.iter().any(|x| matches!(x, Out::Model(m) if m == "gemini-4-argon")));
        // Step 1: set mode -> accept-edits (since auto not listed)
        let s2 = sent(&o);
        assert_eq!(s2[0]["method"], "session/set_config_option");
        assert_eq!(s2[0]["params"]["configId"], "mode");
        assert_eq!(s2[0]["params"]["value"], "accept-edits");

        // Step 2: after mode set, set model -> gemini-4-hydrogen
        let o = p.feed(r#"{"jsonrpc":"2.0","id":10,"result":{"configOptions":[
            {"id":"mode","category":"mode","type":"select","currentValue":"accept-edits","options":[{"value":"accept-edits","name":"Accept Edits"}]},
            {"id":"model","category":"model","type":"select","currentValue":"gemini-4-argon","options":[{"value":"gemini-4-argon","name":"Argon"},{"value":"gemini-4-hydrogen","name":"Hydrogen"}]},
            {"id":"thought_level","category":"thought_level","type":"select","currentValue":"medium","options":[{"value":"low","name":"Low"},{"value":"medium","name":"Medium"},{"value":"high","name":"High"}]}
        ]}}"#);
        let s3 = sent(&o);
        assert_eq!(s3[0]["params"]["configId"], "model");
        assert_eq!(s3[0]["params"]["value"], "gemini-4-hydrogen");

        // Step 3: after model set, set thought_level -> high
        let o = p.feed(r#"{"jsonrpc":"2.0","id":11,"result":{"configOptions":[
            {"id":"mode","category":"mode","type":"select","currentValue":"accept-edits","options":[{"value":"accept-edits","name":"Accept Edits"}]},
            {"id":"model","category":"model","type":"select","currentValue":"gemini-4-hydrogen","options":[{"value":"gemini-4-hydrogen","name":"Hydrogen"}]},
            {"id":"thought_level","category":"thought_level","type":"select","currentValue":"medium","options":[{"value":"low","name":"Low"},{"value":"medium","name":"Medium"},{"value":"high","name":"High"}]}
        ]}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::Model(m) if m == "gemini-4-hydrogen")));
        let s4 = sent(&o);
        assert_eq!(s4[0]["params"]["configId"], "thought_level");
        assert_eq!(s4[0]["params"]["value"], "high");

        // Step 4: after thought_level set, send session/prompt
        let o = p.feed(r#"{"jsonrpc":"2.0","id":12,"result":{"configOptions":[]}}"#);
        let s5 = sent(&o);
        assert_eq!(s5[0]["method"], "session/prompt");
        assert_eq!(s5[0]["params"]["prompt"][0]["text"], "fix bug");

        // Stream chunks accumulate into one assistant item
        let o1 = p.feed(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"Hello "}}}}"#);
        let o2 = p.feed(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"world!"}}}}"#);
        let Out::Item(i1) = &o1[0] else { panic!() };
        let Out::Item(i2) = &o2[0] else { panic!() };
        assert_eq!(i1.id, i2.id);
        assert_eq!(i2.text.as_deref(), Some("Hello world!"));

        // Tool call with inline diff -> Edit + Touch
        p.feed(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"tool_call","toolCallId":"c1","name":"replace_file_content","kind":"edit","title":"src/a.rs","status":"in_progress"}}}"#);
        let o = p.feed(r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed","content":[{"type":"diff","path":"/repo-a/src/a.rs","oldText":"old","newText":"new"}]}}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::Touch(v) if v[0].0 == "/repo-a/src/a.rs" && v[0].1 == "edit")));
        let tool_item = o.iter().find_map(|x| if let Out::Item(i) = x { i.tool.as_ref() } else { None }).unwrap();
        assert_eq!(tool_item.name, "Edit");
        assert_eq!(tool_item.input["old_string"], "old");
        assert_eq!(tool_item.input["new_string"], "new");

        // Completion with PromptResponse.usage
        let o = p.feed(r#"{"jsonrpc":"2.0","id":100,"result":{"stopReason":"end_turn","usage":{"inputTokens":1200,"outputTokens":340}}}"#);
        assert!(p.completed());
        assert!(o.iter().any(|x| matches!(x, Out::Stats(st) if st.ok && st.input_tokens == 1200 && st.output_tokens == 340)));
        assert!(o.iter().any(|x| matches!(x, Out::CloseInput)));
        assert!(sent(&o).iter().any(|m| m["method"] == "session/close"));
    }

    #[test]
    fn resumes_and_handles_missing_session_and_auth_error() {
        let mut p = AntigravityParser::new(AntigravityTurn { session_id: Some("old-1".into()), ..cfg() });
        p.start();
        let o = p.feed(r#"{"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}"#);
        assert_eq!(sent(&o)[0]["method"], "session/resume");
        assert_eq!(sent(&o)[0]["params"]["sessionId"], "old-1");
        let o = p.feed(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32002,"message":"Session not found"}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::ResumeMissing)));
        assert!(p.completed());

        let mut p2 = AntigravityParser::new(cfg());
        p2.start();
        p2.feed(r#"{"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1,"agentCapabilities":{}}}"#);
        let o = p2.feed(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"Authentication required"}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::Item(i) if i.kind == "notice" && i.text.as_deref().unwrap_or("").contains("agy acp --login"))));
    }

    #[test]
    fn elicitation_and_permission_policies() {
        let mut p = AntigravityParser::new(cfg());
        // Form elicitation -> QuestionCard -> accept response
        let o = p.feed(r#"{"jsonrpc":"2.0","id":42,"method":"elicitation/create","params":{"sessionId":"s1","mode":"form","message":"Pick approach","requestedSchema":{"type":"object","properties":{"strategy":{"type":"string","title":"Strategy","oneOf":[{"const":"fast","title":"Fast","description":"Quick"},{"const":"safe","title":"Safe","description":"Thorough"}]}}}}}"#);
        let q = o.iter().find_map(|x| if let Out::Item(i) = x { i.question.clone() } else { None }).unwrap();
        assert_eq!(q.request_id, "42");
        assert_eq!(q.questions[0].options.len(), 2);
        assert!(o.iter().any(|x| matches!(x, Out::Waiting(true))));
        let mut a = Answers::new();
        a.insert("strategy".into(), vec!["Safe".into()]);
        let o = p.answer("42", a);
        assert_eq!(sent(&o)[0]["result"], json!({"action": "accept", "content": {"strategy": "safe"}}));
        assert!(o.iter().any(|x| matches!(x, Out::Waiting(false))));

        // Permission in `edit` mode: in-workspace edit allowed, execute denied
        let o = p.feed(r#"{"jsonrpc":"2.0","id":50,"method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1","kind":"edit","locations":[{"path":"/repo-a/x.rs"}]},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]}}"#);
        assert_eq!(sent(&o)[0]["result"]["outcome"]["optionId"], "allow");
        let o = p.feed(r#"{"jsonrpc":"2.0","id":51,"method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t2","kind":"execute"},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]}}"#);
        assert_eq!(sent(&o)[0]["result"]["outcome"]["optionId"], "deny");

        // Legacy interactive question over session/request_permission
        let o = p.feed(r#"{"jsonrpc":"2.0","id":52,"method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"interaction_1","title":"Choose DB?"},"options":[{"optionId":"0","name":"Postgres","kind":"allow_once"},{"optionId":"1","name":"SQLite","kind":"allow_once"}]}}"#);
        let q = o.iter().find_map(|x| if let Out::Item(i) = x { i.question.clone() } else { None }).unwrap();
        assert_eq!(q.questions[0].question, "Choose DB?");
        let mut a = Answers::new();
        a.insert("0".into(), vec!["SQLite".into()]);
        let o = p.answer("52", a);
        assert_eq!(sent(&o)[0]["result"]["outcome"], json!({"outcome": "selected", "optionId": "1"}));
    }

    #[test]
    fn elicitation_respects_required_and_optional_fields() {
        let mut p = AntigravityParser::new(cfg());
        let o = p.feed(r#"{"jsonrpc":"2.0","id":60,"method":"elicitation/create","params":{"sessionId":"s1","mode":"form","message":"Questions","requestedSchema":{"type":"object","properties":{"q1":{"type":"string","title":"Question 1","oneOf":[{"const":"a","title":"Option A"},{"const":"b","title":"Option B"}]},"q1_other":{"type":"string","title":"Other","description":"Optional free-form answer to: Question 1"},"q2":{"type":"string","title":"Question 2","enum":["x","y"]},"q2_other":{"type":"string","title":"Other","description":"Optional free-form answer to: Question 2"}},"required":["q1","q2"]}}}"#);
        let q = o.iter().find_map(|x| if let Out::Item(i) = x { i.question.clone() } else { None }).unwrap();
        let by_id: HashMap<&str, &Ask> = q.questions.iter().map(|a| (a.id.as_str(), a)).collect();
        assert!(!by_id["q1"].optional);
        assert!(by_id["q1_other"].optional);
        assert!(!by_id["q2"].optional);
        assert!(by_id["q2_other"].optional);

        // Answering only the required fields leaves optional fields out of `content`.
        let mut a = Answers::new();
        a.insert("q1".into(), vec!["Option A".into()]);
        a.insert("q1_other".into(), vec![]);
        a.insert("q2".into(), vec!["y".into()]);
        let o = p.answer("60", a);
        assert_eq!(sent(&o)[0]["result"], json!({"action": "accept", "content": {"q1": "a", "q2": "y"}}));

        // Omitting `required` marks all schema properties as optional per JSON Schema.
        let o = p.feed(r#"{"jsonrpc":"2.0","id":61,"method":"elicitation/create","params":{"sessionId":"s1","mode":"form","message":"Optional note","requestedSchema":{"type":"object","properties":{"note":{"type":"string","title":"Note"}}}}}"#);
        let q = o.iter().find_map(|x| if let Out::Item(i) = x { i.question.clone() } else { None }).unwrap();
        assert!(q.questions[0].optional);
    }
}
