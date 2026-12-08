//! Driver for `claude -p --input-format stream-json --output-format
//! stream-json --verbose --permission-prompt-tool stdio`: the prompt goes in
//! as a stream-json user message and stdin stays open until the result, so
//! permission checks come to us as `can_use_tool` control requests. Those for
//! AskUserQuestion become question cards; the rest are denied, as `-p` does
//! without a prompt tool.

use super::item::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub struct ClaudeParser {
    cwd: String,
    prompt: String,
    tools: HashMap<String, Item>,
    /// AskUserQuestion calls: shown as question items, not tool cards.
    asks_tools: HashSet<String>,
    /// Questions waiting for an answer, by control request id: (tool input, item).
    pending: HashMap<String, (Value, Item)>,
    done: bool,
}

impl ClaudeParser {
    pub fn new(cwd: String, prompt: String) -> Self {
        ClaudeParser { cwd, prompt, tools: HashMap::new(), asks_tools: HashSet::new(), pending: HashMap::new(), done: false }
    }

    fn control_response(request_id: &str, response: Value) -> Out {
        Out::Send(json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": response}}).to_string())
    }

    fn control_request(&mut self, v: &Value, out: &mut Vec<Out>) {
        let request_id = s(v, "request_id").to_string();
        let req = v.get("request").cloned().unwrap_or(Value::Null);
        if s(&req, "subtype") != "can_use_tool" {
            // We register no hooks or SDK MCP servers, so nothing else should come.
            out.push(Out::Send(
                json!({"type": "control_response", "response": {"subtype": "error", "request_id": request_id, "error": format!("unsupported control request: {}", s(&req, "subtype"))}}).to_string(),
            ));
            return;
        }
        let tool = s(&req, "tool_name");
        let input = req.get("input").cloned().unwrap_or(Value::Null);
        if tool != "AskUserQuestion" {
            out.push(Self::control_response(
                &request_id,
                json!({"behavior": "deny", "message": format!("Claude requested permissions to use {tool}, but you haven't granted it yet.")}),
            ));
            return;
        }
        let questions = input
            .get("questions")
            .and_then(Value::as_array)
            .map(|qs| {
                qs.iter()
                    .enumerate()
                    .map(|(i, q)| Ask {
                        id: i.to_string(),
                        header: s(q, "header").to_string(),
                        question: s(q, "question").to_string(),
                        options: q
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|o| o.iter().map(|o| AskOption { label: s(o, "label").to_string(), description: s(o, "description").to_string() }).collect())
                            .unwrap_or_default(),
                        multi_select: q.get("multiSelect").and_then(Value::as_bool).unwrap_or(false),
                        other: true,
                        secret: false,
                        optional: false,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let tool_use_id = s(&req, "tool_use_id");
        let id = if tool_use_id.is_empty() { format!("q-{request_id}") } else { format!("q-{tool_use_id}") };
        let item = Item {
            question: Some(Question { request_id: request_id.clone(), questions, status: "pending".into(), answers: None, asynchronous: false }),
            ..Item::new(id, "question")
        };
        out.push(Out::Item(item.clone()));
        self.pending.insert(request_id, (input, item));
        out.push(Out::Waiting(true));
    }

    fn close_question(&mut self, request_id: &str, status: &str, answers: Option<Answers>) -> Option<Item> {
        let (_, mut item) = self.pending.remove(request_id)?;
        if let Some(q) = item.question.as_mut() {
            q.status = status.into();
            q.answers = answers;
        }
        Some(item)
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

/// `fast_mode_state` of an init or result message (Claude Code 2.1+).
fn fast_state(v: &Value) -> Option<Out> {
    let st = s(v, "fast_mode_state");
    matches!(st, "on" | "off" | "cooldown").then(|| Out::FastState(st.to_string()))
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
                    out.extend(fast_state(&v));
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
                            if name == "AskUserQuestion" {
                                self.asks_tools.insert(id);
                                continue;
                            }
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
                    if self.asks_tools.remove(&id) {
                        continue;
                    }
                    if let Some(mut item) = self.tools.remove(&id) {
                        if let Some(t) = item.tool.as_mut() {
                            let err = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                            t.status = if err { "error" } else { "ok" }.into();
                            t.output = Some(clip(&result_text(b.get("content").unwrap_or(&Value::Null)), MAX_OUTPUT));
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
                out.extend(fast_state(&v));
                out.push(Out::Stats(stats.clone()));
                out.push(Out::Item(Item { stats: Some(stats), ..Item::new(ev_id, "turn") }));
                out.push(Out::CloseInput);
            }
            "control_request" => self.control_request(&v, &mut out),
            "control_cancel_request" => {
                if let Some(item) = self.close_question(s(&v, "request_id"), "cancelled", None) {
                    out.push(Out::Item(item));
                    out.push(Out::Waiting(!self.pending.is_empty()));
                }
            }
            _ => {}
        }
        out
    }

    fn start(&mut self) -> Vec<Out> {
        let msg = json!({"type": "user", "message": {"role": "user", "content": self.prompt}, "parent_tool_use_id": null});
        vec![Out::Send(msg.to_string())]
    }

    fn answer(&mut self, request_id: &str, answers: Answers) -> Vec<Out> {
        let Some((input, _)) = self.pending.get(request_id) else {
            return vec![];
        };
        // Claude Code keys answers by question text; several picks are joined.
        let mut by_text = serde_json::Map::new();
        if let Some(qs) = input.get("questions").and_then(Value::as_array) {
            for (i, q) in qs.iter().enumerate() {
                if let Some(a) = answers.get(&i.to_string()).filter(|a| !a.is_empty()) {
                    by_text.insert(s(q, "question").to_string(), Value::String(a.join(", ")));
                }
            }
        }
        let mut updated = input.clone();
        if let Some(o) = updated.as_object_mut() {
            o.insert("answers".into(), Value::Object(by_text));
        }
        let mut out = vec![Self::control_response(request_id, json!({"behavior": "allow", "updatedInput": updated}))];
        if let Some(item) = self.close_question(request_id, "answered", Some(answers)) {
            out.push(Out::Item(item));
        }
        out.push(Out::Waiting(!self.pending.is_empty()));
        out
    }

    fn finish(&mut self, cancelled: bool) -> Vec<Out> {
        let open: Vec<String> = self.pending.keys().cloned().collect();
        let mut out: Vec<Out> = open.iter().filter_map(|id| self.close_question(id, "cancelled", None)).map(Out::Item).collect();
        out.extend(self.tools
            .drain()
            .map(|(_, mut item)| {
                if let Some(t) = item.tool.as_mut() {
                    t.status = if cancelled { "cancelled" } else { "error" }.into();
                }
                Out::Item(item)
            }));
        out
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
        let mut p = ClaudeParser::new("/repo".into(), "hi".into());
        let o = p.feed(r#"{"type":"system","subtype":"init","session_id":"abc","fast_mode_state":"cooldown"}"#);
        assert!(matches!(&o[0], Out::SessionId(s) if s == "abc"));
        assert!(o.iter().any(|x| matches!(x, Out::FastState(s) if s == "cooldown")));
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

    #[test]
    fn asks_and_answers_through_control_requests() {
        let mut p = ClaudeParser::new("/repo".into(), "hi".into());
        let o = p.start();
        assert!(matches!(&o[0], Out::Send(l) if l.contains("\"type\":\"user\"") && l.contains("\"content\":\"hi\"")));
        let o = p.feed(r#"{"type":"assistant","uuid":"u1","message":{"content":[{"type":"tool_use","id":"t1","name":"AskUserQuestion","input":{}}]}}"#);
        assert!(o.is_empty());
        let o = p.feed(r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"t1","input":{"questions":[{"question":"Which?","header":"Pick","options":[{"label":"A","description":"a"},{"label":"B","description":"b"}],"multiSelect":true}]}}}"#);
        let q = o.iter().find_map(|x| match x { Out::Item(i) => i.question.clone(), _ => None }).unwrap();
        assert_eq!((q.request_id.as_str(), q.status.as_str(), q.questions[0].options.len(), q.questions[0].multi_select), ("r1", "pending", 2, true));
        assert!(o.iter().any(|x| matches!(x, Out::Waiting(true))));
        let mut a = Answers::new();
        a.insert("0".into(), vec!["A".into(), "B".into()]);
        let o = p.answer("r1", a);
        let Out::Send(line) = &o[0] else { panic!() };
        let v: Value = serde_json::from_str(line).unwrap();
        assert_eq!(v.pointer("/response/request_id").and_then(Value::as_str), Some("r1"));
        assert_eq!(v.pointer("/response/response/behavior").and_then(Value::as_str), Some("allow"));
        assert_eq!(v.pointer("/response/response/updatedInput/answers/Which?").and_then(Value::as_str), Some("A, B"));
        assert!(v.pointer("/response/response/updatedInput/questions").is_some());
        assert!(o.iter().any(|x| matches!(x, Out::Item(i) if i.question.as_ref().unwrap().status == "answered")));
        assert!(o.iter().any(|x| matches!(x, Out::Waiting(false))));
        // Its tool result shows no tool card either.
        assert!(p.feed(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#).is_empty());
        // Other permission checks are denied.
        let o = p.feed(r#"{"type":"control_request","request_id":"r2","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm x"}}}"#);
        assert!(matches!(&o[0], Out::Send(l) if l.contains("\"deny\"") && l.contains("r2")));
        let o = p.feed(r#"{"type":"result","subtype":"success","is_error":false,"usage":{}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::CloseInput)));
    }

    #[test]
    fn unanswered_questions_close_as_cancelled() {
        let mut p = ClaudeParser::new("/repo".into(), "hi".into());
        p.feed(r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Q","options":[]}]}}}"#);
        let o = p.finish(true);
        assert!(o.iter().any(|x| matches!(x, Out::Item(i) if i.question.as_ref().unwrap().status == "cancelled")));
    }
}
