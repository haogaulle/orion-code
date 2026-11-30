//! Parser for `claude -p --output-format stream-json --verbose`.

use super::item::*;
use serde_json::Value;
use std::collections::HashMap;

pub struct ClaudeParser {
    cwd: String,
    tools: HashMap<String, Item>,
    done: bool,
}

impl ClaudeParser {
    pub fn new(cwd: String) -> Self {
        ClaudeParser { cwd, tools: HashMap::new(), done: false }
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

pub fn tool_title(name: &str, input: &Value) -> String {
    let t = match name {
        "Bash" => s(input, "command"),
        "Read" | "Edit" | "Write" | "MultiEdit" => s(input, "file_path"),
        "NotebookEdit" | "NotebookRead" => s(input, "notebook_path"),
        "Grep" | "Glob" => s(input, "pattern"),
        "WebFetch" => s(input, "url"),
        "WebSearch" => s(input, "query"),
        "Task" | "Agent" => s(input, "description"),
        "TodoWrite" => "更新任务列表",
        _ => "",
    };
    if !t.is_empty() {
        return t.lines().next().unwrap_or(t).to_string();
    }
    input
        .as_object()
        .and_then(|o| o.values().find_map(Value::as_str))
        .map(|x| x.lines().next().unwrap_or("").chars().take(120).collect())
        .unwrap_or_default()
}

fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match s(p, "type") {
                "text" => Some(s(p, "text").to_string()),
                "image" => Some("[image]".to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

impl Parser for ClaudeParser {
    fn feed(&mut self, line: &str) -> Vec<Out> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![];
        };
        let mut out = Vec::new();
        let ev_id = v.get("uuid").and_then(Value::as_str).map(String::from).unwrap_or_else(crate::store::new_id);
        match s(&v, "type") {
            "system" => {
                if s(&v, "subtype") == "init" {
                    if let Some(id) = v.get("session_id").and_then(Value::as_str) {
                        out.push(Out::SessionId(id.to_string()));
                    }
                    if let Some(m) = v.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()) {
                        out.push(Out::Model(m.to_string()));
                    }
                    if let Some(servers) = super::mcp::from_claude_init(&v) {
                        out.push(Out::Mcp(super::mcp::McpUpdate::Snapshot(servers)));
                    }
                }
            }
            "assistant" => {
                let blocks = v.pointer("/message/content").and_then(Value::as_array).cloned().unwrap_or_default();
                for (i, b) in blocks.iter().enumerate() {
                    match s(b, "type") {
                        "text" => {
                            let t = s(b, "text");
                            if !t.trim().is_empty() {
                                out.push(Out::Item(Item::text(format!("{ev_id}-{i}"), "assistant", t)));
                            }
                        }
                        "thinking" => {
                            let t = s(b, "thinking");
                            if !t.trim().is_empty() {
                                out.push(Out::Item(Item::text(format!("{ev_id}-{i}"), "reasoning", t)));
                            }
                        }
                        "tool_use" => {
                            let id = s(b, "id").to_string();
                            let name = s(b, "name").to_string();
                            let input = b.get("input").cloned().unwrap_or(Value::Null);
                            let mut files = Vec::new();
                            let kind = match name.as_str() {
                                "Write" => Some("write"),
                                "Edit" | "MultiEdit" | "NotebookEdit" => Some("edit"),
                                _ => None,
                            };
                            if let Some(kind) = kind {
                                let p = s(&input, "file_path");
                                let p = if p.is_empty() { s(&input, "notebook_path") } else { p };
                                if !p.is_empty() {
                                    let abs = abs_path(&self.cwd, p);
                                    files.push(abs.clone());
                                    out.push(Out::Touch(vec![(abs, kind.to_string())]));
                                }
                            }
                            let item = Item {
                                tool: Some(ToolCall {
                                    title: tool_title(&name, &input),
                                    name,
                                    input: clip_value(&input, MAX_OUTPUT),
                                    output: None,
                                    status: "running".into(),
                                    files,
                                }),
                                ..Item::new(id.clone(), "tool")
                            };
                            self.tools.insert(id, item.clone());
                            out.push(Out::Item(item));
                        }
                        _ => {}
                    }
                }
            }
            "user" => {
                let blocks = v.pointer("/message/content").and_then(Value::as_array).cloned().unwrap_or_default();
                for b in blocks {
                    if s(&b, "type") != "tool_result" {
                        continue;
                    }
                    let id = s(&b, "tool_use_id").to_string();
                    if let Some(mut item) = self.tools.remove(&id) {
                        if let Some(t) = item.tool.as_mut() {
                            let err = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                            t.status = if err { "error" } else { "ok" }.into();
                            t.output = Some(clip(&result_text(b.get("content").unwrap_or(&Value::Null)), MAX_OUTPUT));
                            // A successful MCP tool call proves its server is connected.
                            if let (false, Some((server, tool))) = (err, super::mcp::split_tool_name(&t.name)) {
                                out.push(Out::Mcp(super::mcp::McpUpdate::Status {
                                    name: server.to_string(),
                                    status: Some("connected".into()),
                                    error: None,
                                    tool: Some(tool.to_string()),
                                }));
                            }
                        }
                        out.push(Out::Item(item));
                    }
                }
            }
            "result" => {
                self.done = true;
                let is_error = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                let usage = v.get("usage").cloned().unwrap_or(Value::Null);
                let tok = |k: &str| usage.get(k).and_then(Value::as_u64).unwrap_or(0);
                let stats = TurnStats {
                    ok: !is_error,
                    duration_ms: v.get("duration_ms").and_then(Value::as_u64),
                    cost_usd: v.get("total_cost_usd").and_then(Value::as_f64),
                    input_tokens: tok("input_tokens") + tok("cache_read_input_tokens") + tok("cache_creation_input_tokens"),
                    output_tokens: tok("output_tokens"),
                };
                if is_error {
                    let msg = v.get("result").and_then(Value::as_str).map(String::from).unwrap_or_else(|| s(&v, "subtype").to_string());
                    out.push(Out::Item(Item::notice("error", msg)));
                }
                if let Some(id) = v.get("session_id").and_then(Value::as_str) {
                    out.push(Out::SessionId(id.to_string()));
                }
                out.push(Out::Stats(stats.clone()));
                out.push(Out::Item(Item { stats: Some(stats), ..Item::new(ev_id, "turn") }));
            }
            _ => {}
        }
        out
    }

    fn finish(&mut self, cancelled: bool) -> Vec<Out> {
        self.tools
            .drain()
            .map(|(_, mut item)| {
                if let Some(t) = item.tool.as_mut() {
                    t.status = if cancelled { "cancelled" } else { "error" }.into();
                }
                Out::Item(item)
            })
            .collect()
    }

    fn completed(&self) -> bool {
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_roundtrip_and_files() {
        let mut p = ClaudeParser::new("/repo".into());
        let o = p.feed(r#"{"type":"system","subtype":"init","session_id":"abc"}"#);
        assert!(matches!(&o[0], Out::SessionId(s) if s == "abc"));
        let o = p.feed(r#"{"type":"assistant","uuid":"u1","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"src/a.rs","old_string":"a","new_string":"b"}}]}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::Touch(v) if v[0].0 == "/repo/src/a.rs")));
        let o = p.feed(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#);
        match &o[0] {
            Out::Item(i) => assert_eq!(i.tool.as_ref().unwrap().status, "ok"),
            _ => panic!(),
        }
        let o = p.feed(r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":10,"total_cost_usd":0.01,"usage":{"input_tokens":5,"output_tokens":7}}"#);
        assert!(p.completed());
        assert!(o.iter().any(|x| matches!(x, Out::Stats(s) if s.output_tokens == 7)));
    }
}
