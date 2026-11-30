use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One entry in a session transcript. Items are upserted by `id`.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    /// "user" | "assistant" | "reasoning" | "tool" | "notice" | "turn"
    pub kind: String,
    pub ts: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolCall>,
    /// For notices: "info" | "warn" | "error"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<TurnStats>,
    /// Files attached to a user message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<super::attach::Attachment>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub name: String,
    pub title: String,
    pub input: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// "running" | "ok" | "error" | "cancelled"
    pub status: String,
    /// Absolute paths this call wrote to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct TurnStats {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl Item {
    pub fn new(id: impl Into<String>, kind: &str) -> Self {
        Item { id: id.into(), kind: kind.into(), ts: crate::store::now_ms(), ..Default::default() }
    }
    pub fn text(id: impl Into<String>, kind: &str, text: impl Into<String>) -> Self {
        Item { text: Some(text.into()), ..Item::new(id, kind) }
    }
    pub fn notice(level: &str, text: impl Into<String>) -> Self {
        Item { level: Some(level.into()), ..Item::text(crate::store::new_id(), "notice", text) }
    }
}

/// What a parser extracted from one line of agent output.
#[derive(Debug)]
pub enum Out {
    Item(Item),
    SessionId(String),
    /// The model the CLI reports it is running with.
    Model(String),
    /// (absolute path, kind)
    Touch(Vec<(String, String)>),
    Stats(TurnStats),
    /// Slash commands the CLI reports it accepts (Claude's `init` event).
    Commands(Vec<String>),
}

pub trait Parser: Send {
    fn feed(&mut self, line: &str) -> Vec<Out>;
    /// Called when the process exits: close anything still open.
    fn finish(&mut self, cancelled: bool) -> Vec<Out>;
    /// Whether a terminal result/turn event was seen.
    fn completed(&self) -> bool;
}

pub const MAX_OUTPUT: usize = 24_000;

pub fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut cut = max;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}\n… ({} bytes truncated)", &s[..cut], s.len() - cut)
}

/// Clip long string values inside a JSON value (e.g. file contents in Write).
pub fn clip_value(v: &Value, max: usize) -> Value {
    match v {
        Value::String(s) => Value::String(clip(s, max)),
        Value::Array(a) => Value::Array(a.iter().map(|x| clip_value(x, max)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), clip_value(x, max))).collect()),
        other => other.clone(),
    }
}

/// Resolve a possibly-relative path against `cwd` and normalise it.
pub fn abs_path(cwd: &str, p: &str) -> String {
    let path = std::path::Path::new(p);
    let joined = if path.is_absolute() { path.to_path_buf() } else { std::path::Path::new(cwd).join(path) };
    // Lexical normalisation of "." and "..".
    let mut out = std::path::PathBuf::new();
    for c in joined.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    crate::proc::norm(out)
}
