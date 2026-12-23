//! Driver for `codex app-server`: JSON-RPC over stdio, one message per line
//! (JSON-RPC 2.0 without the `"jsonrpc"` member). Each turn starts its own
//! server, initializes it, starts or resumes the thread, runs one turn and
//! closes stdin. Unlike `codex exec`, the server lets the agent ask the user
//! (`item/tool/requestUserInput`) and wait for the answer.

use super::item::*;
use serde_json::{json, Value};
use std::collections::HashMap;

/// Everything one turn needs to tell the server.
#[derive(Clone, Debug, Default)]
pub struct CodexTurn {
    pub managed_skills: bool,
    pub cwd: String,
    pub prompt: String,
    /// Image attachments, passed natively.
    pub images: Vec<String>,
    /// The thread to resume, if any.
    pub thread_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub service_tier: Option<String>,
    /// "read-only" | "workspace-write" | "danger-full-access"
    pub sandbox: String,
    /// Writable besides the working directory (workspace-write only).
    pub writable_roots: Vec<String>,
}

/// Feature flags Orion turns on for every app-server (`-c features.<name>=true`):
/// request_user_input comes with collaboration modes, and outside Plan mode it
/// is behind a flag of its own.
pub const FEATURES: &[&str] = &["collaboration_modes", "default_mode_request_user_input"];

/// Whether a warning is only Codex's notice that under-development features
/// are on, naming none but the ones Orion turns on itself.
fn only_our_unstable_features(text: &str) -> bool {
    const MARK: &str = "under-development features enabled:";
    let Some(at) = text.to_lowercase().find(MARK) else {
        return false;
    };
    let rest = &text[at + MARK.len()..];
    let list = rest.split(". ").next().unwrap_or(rest).trim().trim_end_matches('.');
    let names: Vec<&str> = list.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
    !names.is_empty() && names.iter().all(|n| FEATURES.contains(n))
}

const INIT: i64 = 0;
const THREAD: i64 = 1;
const TURN: i64 = 2;
const SKILLS: i64 = 3;
/// Ids from here on are steering requests.
const STEER: i64 = 10;

pub struct CodexParser {
    cfg: CodexTurn,
    /// Prefix for item ids: Codex item ids are only unique within a turn.
    turn: String,
    thread_id: Option<String>,
    open: HashMap<String, Item>,
    /// Questions waiting for an answer, by JSON-RPC request id: (raw id, item).
    pending: HashMap<String, (Value, Item)>,
    /// Async questions of this turn, by item id: answered by steering the turn.
    async_asks: HashMap<String, Item>,
    /// The running turn, for `turn/steer`.
    turn_id: Option<String>,
    next_id: i64,
    /// Thread token totals before this turn's first model call.
    usage_base: Option<(u64, u64)>,
    usage: (u64, u64),
    done: bool,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn request(id: i64, method: &str, params: Value) -> Out {
    Out::Send(json!({"id": id, "method": method, "params": params}).to_string())
}

fn reply(id: &Value, result: Value) -> Out {
    Out::Send(json!({"id": id, "result": result}).to_string())
}

/// Transient transport messages are warnings, not failures.
fn notice_level(msg: &str) -> &'static str {
    if msg.starts_with("Reconnecting") || msg.starts_with("Falling back") {
        "warn"
    } else {
        "error"
    }
}

/// Text of a JSON-RPC error object.
fn error_text(e: &Value) -> String {
    let msg = s(e, "message");
    if msg.is_empty() {
        e.to_string()
    } else {
        msg.to_string()
    }
}

fn is_missing_thread(msg: &str) -> bool {
    let m = msg.to_lowercase();
    super::resume::is_missing_session_error(&m) || m.contains("no rollout") || (m.contains("thread") && m.contains("not found"))
}

impl CodexParser {
    pub fn new(cfg: CodexTurn) -> Self {
        CodexParser {
            cfg,
            turn: crate::store::new_id(),
            thread_id: None,
            open: HashMap::new(),
            pending: HashMap::new(),
            async_asks: HashMap::new(),
            turn_id: None,
            next_id: STEER,
            usage_base: None,
            usage: (0, 0),
            done: false,
        }
    }

    fn start_thread(&self, params: Value, out: &mut Vec<Out>) {
        let method = if self.cfg.thread_id.is_some() { "thread/resume" } else { "thread/start" };
        out.push(request(THREAD, method, params));
    }

    fn thread_params(&self) -> Value {
        let mut p = json!({
            "cwd": self.cfg.cwd,
            "approvalPolicy": "never",
            "sandbox": self.cfg.sandbox,
        });
        if let Some(m) = &self.cfg.model {
            p["model"] = json!(m);
        }
        if let Some(id) = &self.cfg.thread_id {
            p["threadId"] = json!(id);
        }
        p
    }

    /// `model`: what the thread runs on, when known.
    fn turn_params(&self, thread_id: &str, model: Option<&str>) -> Value {
        let mut input = vec![json!({"type": "text", "text": self.cfg.prompt, "text_elements": []})];
        input.extend(self.cfg.images.iter().map(|p| json!({"type": "localImage", "path": p})));
        let mut p = json!({"threadId": thread_id, "input": input});
        if let Some(m) = &self.cfg.model {
            p["model"] = json!(m);
        }
        if let Some(e) = &self.cfg.effort {
            p["effort"] = json!(e);
        }
        if let Some(t) = &self.cfg.service_tier {
            p["serviceTier"] = json!(t);
        }
        if let Some(m) = self.cfg.model.as_deref().or(model) {
            // Default mode, said explicitly: its instructions are the ones that
            // tell the model request_user_input is there to ask the user.
            p["collaborationMode"] = json!({
                "mode": "default",
                "settings": {"model": m, "reasoning_effort": self.cfg.effort, "developer_instructions": null},
            });
        }
        if self.cfg.sandbox == "workspace-write" && !self.cfg.writable_roots.is_empty() {
            p["sandboxPolicy"] = json!({
                "type": "workspaceWrite",
                "writableRoots": self.cfg.writable_roots,
                "networkAccess": false,
                "excludeTmpdirEnvVar": false,
                "excludeSlashTmp": false,
            });
        }
        p
    }

    /// Ends the turn as failed (before the turn itself could report).
    fn fail(&mut self, msg: String, out: &mut Vec<Out>) {
        self.done = true;
        out.push(Out::Item(Item::notice("error", msg)));
        let stats = TurnStats { ok: false, ..Default::default() };
        out.push(Out::Item(Item { stats: Some(stats), ..Item::new(format!("{}-turn", self.turn), "turn") }));
        out.push(Out::CloseInput);
    }

    fn response(&mut self, v: &Value, out: &mut Vec<Out>) {
        let id = v.get("id").and_then(Value::as_i64).unwrap_or(-1);
        if let Some(e) = v.get("error") {
            let msg = error_text(e);
            if id >= STEER {
                out.push(Out::Item(Item::notice("error", format!("回答没能送达 Codex: {msg}"))));
                return;
            }
            if id == THREAD && self.cfg.thread_id.is_some() && is_missing_thread(&msg) {
                out.push(Out::ResumeMissing);
            }
            let what = match id {
                INIT => "初始化 Codex app-server 失败",
                SKILLS => "无法获取 Codex 原生技能列表",
                THREAD if self.cfg.thread_id.is_some() => "续接 Codex 会话失败",
                THREAD => "创建 Codex 会话失败",
                TURN => "开始本轮对话失败",
                _ => "Codex 请求失败",
            };
            self.fail(format!("{what}: {msg}"), out);
            return;
        }
        let result = v.get("result").cloned().unwrap_or(Value::Null);
        match id {
            INIT => {
                out.push(Out::Send(json!({"method": "initialized"}).to_string()));
                if self.cfg.managed_skills {
                    out.push(request(SKILLS, "skills/list", json!({"cwds": [&self.cfg.cwd]})));
                } else {
                    self.start_thread(self.thread_params(), out);
                }
            }
            SKILLS => {
                // Override this thread only. skills/config/write would change the user's CLI.
                let Some(entries) = result.pointer("/data/0/skills").and_then(Value::as_array) else {
                    self.fail("Codex 未返回技能列表".into(), out);
                    return;
                };
                let mut disabled = Vec::new();
                for entry in entries {
                    let Some(path) = entry["path"].as_str() else {
                        self.fail("Codex 未返回技能路径".into(), out);
                        return;
                    };
                    disabled.push(json!({"path": path, "enabled": false}));
                }
                let mut params = self.thread_params();
                params["config"] = json!({"skills.config": disabled});
                self.start_thread(params, out);
            }
            THREAD => {
                let Some(tid) = result.pointer("/thread/id").and_then(Value::as_str).map(String::from) else {
                    self.fail("Codex 没有返回会话 id".into(), out);
                    return;
                };
                out.push(Out::SessionId(tid.clone()));
                let model = result.get("model").and_then(Value::as_str).filter(|m| !m.is_empty());
                if let Some(m) = model {
                    out.push(Out::Model(m.to_string()));
                }
                out.push(request(TURN, "turn/start", self.turn_params(&tid, model)));
                self.thread_id = Some(tid);
            }
            TURN => {
                if let Some(t) = result.pointer("/turn/id").and_then(Value::as_str) {
                    self.turn_id = Some(t.to_string());
                }
            }
            _ => {}
        }
    }

    fn convert(&mut self, item: &Value, completed: bool, out: &mut Vec<Out>) {
        let raw_id = s(item, "id");
        let id = format!("{}-{}", self.turn, if raw_id.is_empty() { crate::store::new_id() } else { raw_id.to_string() });
        let ty = s(item, "type");
        let status = s(item, "status");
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
            "userMessage" | "hookPrompt" | "contextCompaction" | "enteredReviewMode" | "exitedReviewMode" | "sleep" => return,
            "agentMessage" if item.get("questions").and_then(Value::as_array).is_some_and(|q| !q.is_empty()) => {
                // request_user_input_async: the turn goes on; the answer comes back as a message.
                if !completed {
                    return;
                }
                let questions = item["questions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .enumerate()
                    .map(|(i, q)| {
                        let options: Vec<AskOption> = q
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|o| o.iter().filter_map(Value::as_str).map(|l| AskOption { label: l.to_string(), description: String::new() }).collect())
                            .unwrap_or_default();
                        Ask { id: i.to_string(), header: String::new(), question: s(q, "title").to_string(), multi_select: false, other: true, secret: false, optional: false, options }
                    })
                    .collect();
                let built = Item {
                    question: Some(Question { request_id: id.clone(), questions, status: "pending".into(), answers: None, asynchronous: true }),
                    ..Item::new(id.clone(), "question")
                };
                self.async_asks.insert(id.clone(), built.clone());
                built
            }
            "agentMessage" | "plan" => {
                let t = s(item, "text");
                if t.trim().is_empty() {
                    return;
                }
                Item::text(id.clone(), "assistant", t)
            }
            "reasoning" => {
                let join = |k: &str| item.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n\n")).unwrap_or_default();
                let summary = join("summary");
                let t = if summary.trim().is_empty() { join("content") } else { summary };
                if t.trim().is_empty() {
                    return;
                }
                Item::text(id.clone(), "reasoning", t)
            }
            "commandExecution" => {
                let exit = item.get("exitCode").and_then(Value::as_i64);
                let failed = matches!(status, "failed" | "declined") || exit.is_some_and(|c| c != 0);
                let output = Some(s(item, "aggregatedOutput")).filter(|o| !o.is_empty()).map(|o| clip(o, MAX_OUTPUT));
                tool(
                    "Shell",
                    s(item, "command").to_string(),
                    json!({ "command": s(item, "command"), "exit_code": exit }),
                    output,
                    status_of(!failed),
                    vec![],
                )
            }
            "fileChange" => {
                let changes = item.get("changes").and_then(Value::as_array).cloned().unwrap_or_default();
                let mut files = Vec::new();
                let mut touches = Vec::new();
                let mut shown = Vec::new();
                for c in &changes {
                    let p = s(c, "path");
                    if p.is_empty() {
                        continue;
                    }
                    let abs = abs_path(&self.cfg.cwd, p);
                    let kind = c.pointer("/kind/type").and_then(Value::as_str).or_else(|| c.get("kind").and_then(Value::as_str)).unwrap_or("update");
                    if completed && status == "completed" {
                        touches.push((abs.clone(), match kind { "add" => "write", "delete" => "delete", _ => "edit" }.to_string()));
                    }
                    shown.push(json!({"path": p, "kind": kind}));
                    files.push(abs);
                }
                if !touches.is_empty() {
                    out.push(Out::Touch(touches));
                }
                let title = files.iter().map(|f| f.rsplit('/').next().unwrap_or(f)).collect::<Vec<_>>().join(", ");
                tool("Edit", title, Value::Array(shown), None, status_of(!matches!(status, "failed" | "declined")), files)
            }
            "mcpToolCall" => {
                let output = item
                    .get("error")
                    .filter(|e| !e.is_null())
                    .map(|e| s(e, "message").to_string())
                    .or_else(|| item.get("result").filter(|r| !r.is_null()).map(|r| clip(&r.to_string(), MAX_OUTPUT)));
                tool(
                    &format!("mcp:{}", s(item, "server")),
                    s(item, "tool").to_string(),
                    clip_value(item.get("arguments").unwrap_or(&Value::Null), MAX_OUTPUT),
                    output,
                    status_of(status != "failed"),
                    vec![],
                )
            }
            "webSearch" => tool("WebSearch", s(item, "query").to_string(), json!({"query": s(item, "query")}), None, status_of(true), vec![]),
            "imageView" => tool("Read", s(item, "path").to_string(), json!({"path": s(item, "path")}), None, status_of(true), vec![]),
            "" => return,
            _ => tool(ty, s(item, "tool").to_string(), clip_value(item, MAX_OUTPUT), None, status_of(!matches!(status, "failed" | "declined")), vec![]),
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

    fn notification(&mut self, method: &str, p: &Value, out: &mut Vec<Out>) {
        match method {
            "item/started" | "item/completed" => {
                if let Some(item) = p.get("item") {
                    self.convert(item, method == "item/completed", out);
                }
            }
            "turn/plan/updated" => {
                let steps: Vec<Value> = p
                    .get("plan")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(|st| json!({"text": s(st, "step"), "completed": s(st, "status") == "completed", "status": if s(st, "status") == "inProgress" { "in_progress" } else { s(st, "status") }})).collect())
                    .unwrap_or_default();
                out.push(Out::Item(Item {
                    tool: Some(ToolCall { name: "TodoWrite".into(), title: "更新任务列表".into(), input: Value::Array(steps), output: None, status: "ok".into(), files: vec![] }),
                    ..Item::new(format!("{}-plan", self.turn), "tool")
                }));
            }
            "thread/tokenUsage/updated" => {
                let u = p.get("tokenUsage").cloned().unwrap_or(Value::Null);
                let get = |k: &str, f: &str| u.pointer(&format!("/{k}/{f}")).and_then(Value::as_u64).unwrap_or(0);
                let total = (get("total", "inputTokens"), get("total", "outputTokens"));
                let base = *self.usage_base.get_or_insert((
                    total.0.saturating_sub(get("last", "inputTokens")),
                    total.1.saturating_sub(get("last", "outputTokens")),
                ));
                self.usage = (total.0.saturating_sub(base.0), total.1.saturating_sub(base.1));
            }
            "error" => {
                let msg = p.pointer("/error/message").and_then(Value::as_str).unwrap_or("error");
                let retry = p.get("willRetry").and_then(Value::as_bool).unwrap_or(false);
                out.push(Out::Item(Item::notice(if retry { "warn" } else { notice_level(msg) }, msg)));
            }
            // Config the server could not use (an unknown feature flag, say) shows up here.
            "configWarning" => {
                let details = s(p, "details");
                let msg = if details.is_empty() { s(p, "summary").to_string() } else { format!("{}\n{details}", s(p, "summary")) };
                if !only_our_unstable_features(&msg) {
                    out.push(Out::Item(Item::notice("warn", format!("Codex 配置警告: {msg}"))));
                }
            }
            "warning" => {
                let msg = s(p, "message");
                if !only_our_unstable_features(msg) {
                    out.push(Out::Item(Item::notice("warn", msg)));
                }
            }
            "serverRequest/resolved" => {
                // Answered elsewhere or given up on by the server.
                let key = p.get("requestId").map(|r| r.as_str().map(String::from).unwrap_or_else(|| r.to_string())).unwrap_or_default();
                if let Some(item) = self.close_question(&key, "cancelled", None) {
                    out.push(Out::Item(item));
                    out.push(Out::Waiting(!self.pending.is_empty()));
                }
            }
            "turn/started" => {
                if let Some(t) = p.pointer("/turn/id").and_then(Value::as_str) {
                    self.turn_id = Some(t.to_string());
                }
            }
            "turn/completed" => {
                self.done = true;
                let turn = p.get("turn").cloned().unwrap_or(Value::Null);
                let status = s(&turn, "status");
                if let Some(e) = turn.get("error").filter(|e| !e.is_null()) {
                    let msg = s(e, "message");
                    if !msg.is_empty() {
                        out.push(Out::Item(Item::notice(if status == "interrupted" { "warn" } else { "error" }, msg)));
                    }
                }
                let stats = TurnStats {
                    ok: status == "completed",
                    duration_ms: turn.get("durationMs").and_then(Value::as_u64),
                    cost_usd: None,
                    input_tokens: self.usage.0,
                    output_tokens: self.usage.1,
                };
                out.push(Out::Stats(stats.clone()));
                out.push(Out::Item(Item { stats: Some(stats), ..Item::new(format!("{}-turn", self.turn), "turn") }));
                out.push(Out::CloseInput);
            }
            _ => {}
        }
    }

    fn server_request(&mut self, id: &Value, method: &str, p: &Value, out: &mut Vec<Out>) {
        match method {
            "item/tool/requestUserInput" => {
                let questions: Vec<Ask> = p
                    .get("questions")
                    .and_then(Value::as_array)
                    .map(|qs| {
                        qs.iter()
                            .map(|q| {
                                let options: Vec<AskOption> = q
                                    .get("options")
                                    .and_then(Value::as_array)
                                    .map(|o| o.iter().map(|o| AskOption { label: s(o, "label").to_string(), description: s(o, "description").to_string() }).collect())
                                    .unwrap_or_default();
                                Ask {
                                    id: s(q, "id").to_string(),
                                    header: s(q, "header").to_string(),
                                    question: s(q, "question").to_string(),
                                    multi_select: false,
                                    // With no options the answer can only be typed.
                                    other: q.get("isOther").and_then(Value::as_bool).unwrap_or(false) || options.is_empty(),
                                    secret: q.get("isSecret").and_then(Value::as_bool).unwrap_or(false),
                                    optional: false,
                                    options,
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let key = id.as_str().map(String::from).unwrap_or_else(|| id.to_string());
                let item_id = s(p, "itemId");
                let item = Item {
                    question: Some(Question { request_id: key.clone(), questions, status: "pending".into(), answers: None, asynchronous: false }),
                    ..Item::new(format!("{}-q-{}", self.turn, if item_id.is_empty() { key.as_str() } else { item_id }), "question")
                };
                out.push(Out::Item(item.clone()));
                self.pending.insert(key, (id.clone(), item));
                out.push(Out::Waiting(true));
            }
            // The approval policy is "never", so these should not come; refuse if they do.
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => out.push(reply(id, json!({"decision": "decline"}))),
            "applyPatchApproval" | "execCommandApproval" => out.push(reply(id, json!({"decision": "denied"}))),
            "mcpServer/elicitation/request" => out.push(reply(id, json!({"action": "decline", "content": null}))),
            _ => out.push(Out::Send(json!({"id": id, "error": {"code": -32601, "message": format!("{method} is not supported by this client")}}).to_string())),
        }
    }

    fn close_question(&mut self, key: &str, status: &str, answers: Option<Answers>) -> Option<Item> {
        let (_, mut item) = self.pending.remove(key)?;
        if let Some(q) = item.question.as_mut() {
            q.status = status.into();
            q.answers = answers;
        }
        Some(item)
    }
}

impl Parser for CodexParser {
    fn start(&mut self) -> Vec<Out> {
        vec![request(
            INIT,
            "initialize",
            json!({
                "clientInfo": {"name": "orion_code", "title": "Orion Code", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": true, "requestAttestation": false},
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
        if let Some(mut item) = self.async_asks.remove(request_id) {
            let (Some(thread), Some(turn)) = (self.thread_id.clone(), self.turn_id.clone()) else {
                return vec![Out::Item(Item::notice("error", "回答没能送达 Codex：这一轮还没有开始"))];
            };
            if self.done {
                return vec![Out::Item(Item::notice("error", "这一轮已经结束，请把回答作为新消息发送"))];
            }
            let q = item.question.as_mut().unwrap();
            let text = async_answer_text(&q.questions, &answers);
            q.status = "answered".into();
            q.answers = Some(answers);
            let id = self.next_id;
            self.next_id += 1;
            let params = json!({"threadId": thread, "expectedTurnId": turn, "input": [{"type": "text", "text": text, "text_elements": []}]});
            return vec![request(id, "turn/steer", params), Out::Item(item)];
        }
        let Some((raw, _)) = self.pending.get(request_id) else {
            return vec![];
        };
        let raw = raw.clone();
        let result: serde_json::Map<String, Value> = answers.iter().map(|(k, a)| (k.clone(), json!({"answers": a}))).collect();
        let mut out = vec![reply(&raw, json!({"answers": result}))];
        if let Some(item) = self.close_question(request_id, "answered", Some(answers)) {
            out.push(Out::Item(item));
        }
        out.push(Out::Waiting(!self.pending.is_empty()));
        out
    }

    fn finish(&mut self, cancelled: bool) -> Vec<Out> {
        let open: Vec<String> = self.pending.keys().cloned().collect();
        let mut out: Vec<Out> = open.iter().filter_map(|k| self.close_question(k, "cancelled", None)).map(Out::Item).collect();
        out.extend(self.open.drain().map(|(_, mut item)| {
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

    fn sent(o: &[Out]) -> Vec<Value> {
        o.iter().filter_map(|x| if let Out::Send(l) = x { serde_json::from_str(l).ok() } else { None }).collect()
    }

    fn cfg() -> CodexTurn {
        CodexTurn {
            managed_skills: false,
            cwd: "/ws".into(),
            prompt: "do it".into(),
            images: vec!["/a.png".into()],
            thread_id: None,
            model: Some("gpt-5".into()),
            effort: Some("high".into()),
            service_tier: Some("fast".into()),
            sandbox: "workspace-write".into(),
            writable_roots: vec!["/m".into()],
        }
    }

    #[test]
    fn managed_skills_disable_native_paths_for_start_and_resume() {
        for thread_id in [None, Some("old".into())] {
            let method = if thread_id.is_some() { "thread/resume" } else { "thread/start" };
            let mut p = CodexParser::new(CodexTurn { managed_skills: true, thread_id, ..cfg() });
            let init = sent(&p.feed(r#"{"id":0,"result":{}}"#));
            assert_eq!(init[1]["method"], "skills/list");
            assert_eq!(init[1]["params"]["cwds"], json!(["/ws"]));
            let reply = json!({"id": SKILLS, "result": {"data": [{"skills": [{"path": "/local/SKILL.md"}]}]}});
            let messages = sent(&p.feed(&reply.to_string()));
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0]["method"], method);
            assert_eq!(messages[0]["params"]["config"]["skills.config"], json!([{"path": "/local/SKILL.md", "enabled": false}]));
        }
    }

    #[test]
    fn handshake_starts_thread_and_turn() {
        let mut p = CodexParser::new(cfg());
        let s0 = sent(&p.start());
        assert_eq!((s0[0]["method"].as_str(), s0[0]["id"].as_i64()), (Some("initialize"), Some(0)));
        assert!(s0[0].get("jsonrpc").is_none());
        let o = p.feed(r#"{"id":0,"result":{"userAgent":"x"}}"#);
        let s1 = sent(&o);
        assert_eq!(s1[0]["method"], "initialized");
        assert_eq!(s1[1]["method"], "thread/start");
        assert_eq!(s1[1]["params"]["sandbox"], "workspace-write");
        assert_eq!(s1[1]["params"]["approvalPolicy"], "never");
        let o = p.feed(r#"{"id":1,"result":{"thread":{"id":"th1"},"model":"gpt-5"}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::SessionId(s) if s == "th1")));
        let t = &sent(&o)[0];
        assert_eq!(t["method"], "turn/start");
        assert_eq!(t["params"]["threadId"], "th1");
        assert_eq!(t["params"]["input"][0]["text"], "do it");
        assert_eq!(t["params"]["input"][1], json!({"type": "localImage", "path": "/a.png"}));
        assert_eq!(t["params"]["effort"], "high");
        assert_eq!(t["params"]["serviceTier"], "fast");
        assert_eq!(t["params"]["sandboxPolicy"]["writableRoots"], json!(["/m"]));
        assert_eq!(t["params"]["collaborationMode"]["mode"], "default");
        assert_eq!(t["params"]["collaborationMode"]["settings"]["model"], "gpt-5");
        assert_eq!(t["params"]["collaborationMode"]["settings"]["reasoning_effort"], "high");
        assert!(t["params"]["collaborationMode"]["settings"]["developer_instructions"].is_null());
    }

    #[test]
    fn resumes_and_resets_a_missing_thread() {
        let mut p = CodexParser::new(CodexTurn { thread_id: Some("old".into()), ..cfg() });
        p.start();
        let s1 = sent(&p.feed(r#"{"id":0,"result":{}}"#));
        assert_eq!(s1[1]["method"], "thread/resume");
        assert_eq!(s1[1]["params"]["threadId"], "old");
        let o = p.feed(r#"{"id":1,"error":{"code":-32600,"message":"no rollout found for thread id old"}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::ResumeMissing)));
        assert!(o.iter().any(|x| matches!(x, Out::CloseInput)));
        assert!(p.completed());
    }

    #[test]
    fn items_questions_and_completion() {
        let mut p = CodexParser::new(cfg());
        let o = p.feed(r#"{"method":"item/started","params":{"threadId":"t","turnId":"u","item":{"type":"commandExecution","id":"c1","command":"ls","status":"inProgress","aggregatedOutput":null,"exitCode":null}}}"#);
        assert!(matches!(&o[0], Out::Item(i) if i.tool.as_ref().unwrap().status == "running"));
        let o = p.feed(r#"{"method":"item/completed","params":{"item":{"type":"fileChange","id":"f1","status":"completed","changes":[{"path":"a/b.txt","kind":{"type":"add"},"diff":""}]}}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::Touch(v) if v[0].0 == "/ws/a/b.txt" && v[0].1 == "write")));

        let o = p.feed(r#"{"id":7,"method":"item/tool/requestUserInput","params":{"threadId":"t","turnId":"u","itemId":"i9","isBlocking":true,"questions":[{"id":"fix","header":"Scope","question":"Fix backend too?","isOther":false,"isSecret":false,"options":[{"label":"Yes","description":"y"},{"label":"No","description":"n"}]}]}}"#);
        let q = o.iter().find_map(|x| if let Out::Item(i) = x { i.question.clone() } else { None }).unwrap();
        assert_eq!((q.request_id.as_str(), q.questions[0].id.as_str(), q.questions[0].other), ("7", "fix", false));
        assert!(o.iter().any(|x| matches!(x, Out::Waiting(true))));
        let mut a = Answers::new();
        a.insert("fix".into(), vec!["Yes".into()]);
        let o = p.answer("7", a);
        assert_eq!(sent(&o)[0], json!({"id": 7, "result": {"answers": {"fix": {"answers": ["Yes"]}}}}));
        assert!(o.iter().any(|x| matches!(x, Out::Waiting(false))));

        p.feed(r#"{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":1100,"outputTokens":60},"last":{"inputTokens":100,"outputTokens":10}}}}"#);
        p.feed(r#"{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"inputTokens":1300,"outputTokens":80},"last":{"inputTokens":200,"outputTokens":20}}}}"#);
        let o = p.feed(r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u","status":"completed","error":null,"durationMs":1234}}}"#);
        assert!(o.iter().any(|x| matches!(x, Out::Stats(s) if s.ok && s.input_tokens == 300 && s.output_tokens == 30 && s.duration_ms == Some(1234))));
        assert!(o.iter().any(|x| matches!(x, Out::CloseInput)));
        assert!(p.completed());
        // The running command never completed.
        assert_eq!(p.finish(true).len(), 1);
    }

    #[test]
    fn async_questions_become_cards_answered_by_steering() {
        let mut p = CodexParser::new(cfg());
        p.start();
        p.feed(r#"{"id":0,"result":{}}"#);
        p.feed(r#"{"id":1,"result":{"thread":{"id":"th1"}}}"#);
        p.feed(r#"{"id":2,"result":{"turn":{"id":"tu1"}}}"#);
        assert!(p.feed(r#"{"method":"item/started","params":{"item":{"type":"agentMessage","id":"m1","text":"","delivery":"async","questions":[{"title":"Looks right?","options":["Yes","No"]}]}}}"#).is_empty());
        let o = p.feed(r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"m1","text":"Looks right?\n- Yes\n- No","delivery":"async","questions":[{"title":"Looks right?","options":["Yes","No"]}]}}}"#);
        let q = o.iter().find_map(|x| if let Out::Item(i) = x { i.question.clone() } else { None }).unwrap();
        assert!(q.asynchronous && q.questions[0].question == "Looks right?" && q.questions[0].options.len() == 2);
        assert!(!o.iter().any(|x| matches!(x, Out::Waiting(_))));
        let mut a = Answers::new();
        a.insert("0".into(), vec!["No".into()]);
        let o = p.answer(&q.request_id, a);
        let s0 = sent(&o);
        assert_eq!(s0[0]["method"], "turn/steer");
        assert_eq!(s0[0]["params"]["expectedTurnId"], "tu1");
        assert_eq!(s0[0]["params"]["input"][0]["text"], "Looks right?\n→ No");
        assert!(o.iter().any(|x| matches!(x, Out::Item(i) if i.question.as_ref().unwrap().status == "answered")));
        // A failed steer is reported, not a failed turn.
        let o = p.feed(r#"{"id":10,"error":{"message":"turn mismatch"}}"#);
        assert!(matches!(&o[0], Out::Item(i) if i.kind == "notice") && !p.completed());
    }

    #[test]
    fn hides_the_unstable_feature_warning_for_our_own_flags() {
        let ours = "Under-development features enabled: default_mode_request_user_input. Under-development features are incomplete and may behave unpredictably. To suppress this warning, set `suppress_unstable_features_warning = true` in C:\\Users\\u\\.codex\\config.toml.";
        assert!(only_our_unstable_features(ours));
        assert!(only_our_unstable_features("Under-development features enabled: collaboration_modes, default_mode_request_user_input."));
        assert!(!only_our_unstable_features("Under-development features enabled: default_mode_request_user_input, memories. Under-development …"));
        assert!(!only_our_unstable_features("unknown feature `foo`"));
        let mut p = CodexParser::new(cfg());
        let line = json!({"method": "configWarning", "params": {"summary": ours, "details": null}}).to_string();
        assert!(p.feed(&line).is_empty());
        let line = json!({"method": "warning", "params": {"threadId": null, "message": ours}}).to_string();
        assert!(p.feed(&line).is_empty());
        let line = json!({"method": "configWarning", "params": {"summary": "Under-development features enabled: memories.", "details": null}}).to_string();
        assert_eq!(p.feed(&line).len(), 1);
    }

    #[test]
    fn unsupported_requests_are_refused() {
        let mut p = CodexParser::new(cfg());
        let o = sent(&p.feed(r#"{"id":"x","method":"item/tool/call","params":{}}"#));
        assert_eq!(o[0]["id"], "x");
        assert_eq!(o[0]["error"]["code"], -32601);
        let o = sent(&p.feed(r#"{"id":3,"method":"item/commandExecution/requestApproval","params":{}}"#));
        assert_eq!(o[0]["result"]["decision"], "decline");
    }
}
