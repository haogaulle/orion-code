//! Parser for `codex exec --json` (thread/turn/item events).

use super::item::*;
use serde_json::Value;
use std::collections::HashMap;

pub struct CodexParser {
    cwd: String,
    turn: String,
    open: HashMap<String, Item>,
    done: bool,
}

impl CodexParser {
    pub fn new(cwd: String) -> Self {
        CodexParser { cwd, turn: crate::store::new_id(), open: HashMap::new(), done: false }
    }

    fn convert(&mut self, item: &Value, completed: bool, out: &mut Vec<Out>) {
        let s = |k: &str| item.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let raw_id = s("id");
        let id = format!("{}-{}", self.turn, if raw_id.is_empty() { crate::store::new_id() } else { raw_id });
        let ty = item.get("type").or_else(|| item.get("item_type")).and_then(Value::as_str).unwrap_or("");
        let status_of = |ok: bool| -> String {
            if !completed {
                "running".into()
            } else if ok {
                "ok".into()
            } else {
                "error".into()
            }
        };
        let tool = |name: &str, title: String, input: Value, output: Option<String>, status: String, files: Vec<String>| Item {
            tool: Some(ToolCall { name: name.into(), title, input, output, status, files }),
            ..Item::new(id.clone(), "tool")
        };
        let built = match ty {
            "agent_message" | "assistant_message" => {
                let t = s("text");
                if t.trim().is_empty() {
                    return;
                }
                Item::text(id.clone(), "assistant", t)
            }
            "reasoning" => {
                let t = s("text");
                if t.trim().is_empty() {
                    return;
                }
                Item::text(id.clone(), "reasoning", t)
            }
            "command_execution" => {
                let exit = item.get("exit_code").and_then(Value::as_i64);
                let failed = s("status") == "failed" || exit.is_some_and(|c| c != 0);
                let output = Some(s("aggregated_output")).filter(|o| !o.is_empty()).map(|o| clip(&o, MAX_OUTPUT));
                tool(
                    "Shell",
                    s("command"),
                    serde_json::json!({ "command": s("command"), "exit_code": exit }),
                    output,
                    status_of(!failed),
                    vec![],
                )
            }
            "file_change" => {
                let changes = item.get("changes").and_then(Value::as_array).cloned().unwrap_or_default();
                let mut files = Vec::new();
                let mut touches = Vec::new();
                for c in &changes {
                    let p = c.get("path").and_then(Value::as_str).unwrap_or("");
                    if p.is_empty() {
                        continue;
                    }
                    let abs = abs_path(&self.cwd, p);
                    let kind = c.get("kind").and_then(Value::as_str).unwrap_or("update");
                    touches.push((abs.clone(), match kind { "add" => "write", "delete" => "delete", _ => "edit" }.to_string()));
                    files.push(abs);
                }
                if !touches.is_empty() {
                    out.push(Out::Touch(touches));
                }
                let title = files.iter().map(|f| f.rsplit('/').next().unwrap_or(f)).collect::<Vec<_>>().join(", ");
                tool("Edit", title, Value::Array(changes), None, status_of(s("status") != "failed"), files)
            }
            "mcp_tool_call" => {
                if completed && s("status") != "failed" && item.get("error").map_or(true, Value::is_null) {
                    out.push(Out::Mcp(super::mcp::McpUpdate::Status { name: s("server"), status: Some("connected".into()), error: None, tool: Some(s("tool")) }));
                }
                tool(
                &format!("mcp:{}", s("server")),
                s("tool"),
                clip_value(item.get("arguments").unwrap_or(&Value::Null), MAX_OUTPUT),
                item.get("result").map(|r| clip(&r.to_string(), MAX_OUTPUT)).or_else(|| item.get("error").map(|e| e.to_string())),
                status_of(s("status") != "failed"),
                vec![],
            )
            }
            "web_search" => tool("WebSearch", s("query"), item.clone(), None, status_of(true), vec![]),
            "todo_list" => tool("TodoWrite", "更新任务列表".into(), item.get("items").cloned().unwrap_or(Value::Null), None, status_of(true), vec![]),
            "error" => {
                push_failure(&s("message"), out);
                Item::notice(notice_level(&s("message")), s("message"))
            }
            _ => {
                if ty.is_empty() {
                    return;
                }
                tool(ty, s("title"), clip_value(item, MAX_OUTPUT), None, status_of(true), vec![])
            }
        };
        if built.kind == "tool" {
            if completed {
                self.open.remove(&built.id);
            } else {
                self.open.insert(built.id.clone(), built.clone());
            }
        }
        out.push(Out::Item(built));
    }
}

/// "MCP client for `x` failed to start" marks that server failed.
fn push_failure(msg: &str, out: &mut Vec<Out>) {
    if let Some((name, error)) = super::mcp::codex_failure(msg) {
        out.push(Out::Mcp(super::mcp::McpUpdate::Status { name, status: Some("failed".into()), error: Some(error), tool: None }));
    }
}

/// Transient transport messages are warnings, not failures.
fn notice_level(msg: &str) -> &'static str {
    if msg.starts_with("Reconnecting") || msg.starts_with("Falling back") {
        "warn"
    } else {
        "error"
    }
}

impl Parser for CodexParser {
    fn feed(&mut self, line: &str) -> Vec<Out> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![];
        };
        let mut out = Vec::new();
        let ty = v.get("type").and_then(Value::as_str).unwrap_or("");
        match ty {
            "thread.started" => {
                if let Some(id) = v.get("thread_id").and_then(Value::as_str) {
                    out.push(Out::SessionId(id.to_string()));
                }
            }
            "turn.started" => {}
            "item.started" | "item.updated" | "item.completed" => {
                if let Some(item) = v.get("item") {
                    self.convert(item, ty == "item.completed", &mut out);
                }
            }
            "turn.completed" => {
                self.done = true;
                let u = v.get("usage").cloned().unwrap_or(Value::Null);
                let tok = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
                let stats = TurnStats { ok: true, duration_ms: None, cost_usd: None, input_tokens: tok("input_tokens"), output_tokens: tok("output_tokens") };
                out.push(Out::Stats(stats.clone()));
                out.push(Out::Item(Item { stats: Some(stats), ..Item::new(format!("{}-turn", self.turn), "turn") }));
            }
            "turn.failed" => {
                self.done = true;
                let msg = v.pointer("/error/message").and_then(Value::as_str).unwrap_or("turn failed");
                out.push(Out::Item(Item::notice("error", msg)));
                let stats = TurnStats { ok: false, ..Default::default() };
                out.push(Out::Item(Item { stats: Some(stats), ..Item::new(format!("{}-turn", self.turn), "turn") }));
            }
            "error" => {
                let msg = v.get("message").and_then(Value::as_str).unwrap_or("error");
                push_failure(msg, &mut out);
                out.push(Out::Item(Item::notice(notice_level(msg), msg)));
            }
            _ => {}
        }
        out
    }

    fn finish(&mut self, cancelled: bool) -> Vec<Out> {
        self.open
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
    fn parses_codex_stream() {
        let mut p = CodexParser::new("/ws".into());
        let o = p.feed(r#"{"type":"thread.started","thread_id":"th1"}"#);
        assert!(matches!(&o[0], Out::SessionId(s) if s == "th1"));
        let o = p.feed(r#"{"type":"item.started","item":{"id":"item_1","type":"command_execution","command":"ls","aggregated_output":"","exit_code":null,"status":"in_progress"}}"#);
        assert!(matches!(&o[0], Out::Item(i) if i.tool.as_ref().unwrap().status == "running"));
        let o = p.feed(r#"{"type":"item.completed","item":{"id":"item_2","type":"file_change","changes":[{"path":"a/b.txt","kind":"add"}],"status":"completed"}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::Touch(v) if v[0].0 == "/ws/a/b.txt" && v[0].1 == "write")));
        let fin = p.finish(true);
        assert_eq!(fin.len(), 1);
        p.feed(r#"{"type":"turn.completed","usage":{"input_tokens":3,"output_tokens":4}}"#);
        assert!(p.completed());
    }
}
