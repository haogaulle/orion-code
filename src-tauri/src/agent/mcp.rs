//! MCP server connection status of a session.
//!
//! Each turn starts a fresh CLI process, which connects to its MCP servers
//! anew, so the status shown is the one of the latest turn (or of an explicit
//! check):
//! - Claude Code reports every server and its status in the `system/init`
//!   event of `stream-json`, and lists the `mcp__<server>__<tool>` tools.
//! - Codex doesn't report MCP startup in `exec --json`; its servers are read
//!   from the config, then marked connected when a tool call succeeds, or
//!   failed when Codex reports that the server failed to start.
//! - A check runs `claude mcp list` (which health-checks every server in the
//!   session's directory) or `codex mcp list --json`.

use crate::error::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpServer {
    pub name: String,
    /// "connected" | "failed" | "needs-auth" | "pending" | "disabled" | "configured" (status unknown)
    pub status: String,
    /// Tool names without the `mcp__<server>__` prefix.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Command or URL of the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct McpState {
    pub servers: Vec<McpServer>,
    /// "turn" (reported during a turn) | "config" (Codex config, before any report) | "check"
    pub source: String,
    pub updated_at: i64,
}

/// A change reported by a parser.
#[derive(Debug)]
pub enum McpUpdate {
    /// The full list of servers (replaces what was known).
    Snapshot(Vec<McpServer>),
    /// One server's status; `name` may be the normalised form used in tool names.
    Status { name: String, status: Option<String>, error: Option<String>, tool: Option<String> },
}

/// Server names as they appear in tool names (`mcp__<norm>__tool`).
pub fn norm_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

impl McpState {
    pub fn apply(&mut self, u: McpUpdate, now: i64) {
        self.updated_at = now;
        match u {
            McpUpdate::Snapshot(servers) => {
                self.servers = servers;
                self.source = "turn".into();
            }
            McpUpdate::Status { name, status, error, tool } => {
                let key = norm_name(&name);
                let idx = match self.servers.iter().position(|s| s.name == name || norm_name(&s.name) == key) {
                    Some(i) => i,
                    None => {
                        self.servers.push(McpServer { name: name.clone(), status: "configured".into(), ..Default::default() });
                        self.servers.len() - 1
                    }
                };
                let s = &mut self.servers[idx];
                if let Some(st) = status {
                    if st == "connected" {
                        s.error = None;
                    }
                    s.status = st;
                }
                if let Some(e) = error {
                    s.error = Some(e);
                }
                if let Some(t) = tool.filter(|t| !t.is_empty()) {
                    if !s.tools.contains(&t) {
                        s.tools.push(t);
                    }
                }
                if self.source == "config" {
                    self.source = "turn".into();
                }
            }
        }
    }
}

/// `mcp_servers` + `tools` of Claude's `system/init` event.
pub fn from_claude_init(v: &Value) -> Option<Vec<McpServer>> {
    let list = v.get("mcp_servers")?.as_array()?;
    let tools: Vec<&str> = v.get("tools").and_then(Value::as_array).map(|t| t.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    Some(
        list.iter()
            .filter_map(|s| {
                let name = s.get("name").and_then(Value::as_str)?.to_string();
                let status = s.get("status").and_then(Value::as_str).unwrap_or("configured");
                let prefix = format!("mcp__{}__", norm_name(&name));
                let tools = tools.iter().filter_map(|t| t.strip_prefix(&prefix)).map(String::from).collect();
                let error = s.get("error").and_then(Value::as_str).filter(|e| !e.is_empty()).map(String::from);
                Some(McpServer { name, status: claude_status(status), tools, error, detail: None })
            })
            .collect(),
    )
}

fn claude_status(s: &str) -> String {
    match s.to_ascii_lowercase().as_str() {
        "connected" | "ok" | "ready" => "connected",
        "failed" | "error" => "failed",
        "needs-auth" | "needs_auth" | "unauthorized" => "needs-auth",
        "pending" | "connecting" => "pending",
        "disabled" => "disabled",
        _ => "configured",
    }
    .into()
}

/// `mcp__server__tool` → (server, tool).
pub fn split_tool_name(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix("mcp__")?.split_once("__")
}

/// Codex reports a server that didn't start as "MCP client for `name` failed to start: …".
pub fn codex_failure(msg: &str) -> Option<(String, String)> {
    let i = msg.find("MCP client for `")?;
    let rest = &msg[i + "MCP client for `".len()..];
    let end = rest.find('`')?;
    let name = rest[..end].to_string();
    let line = msg[i..].lines().next().unwrap_or("").to_string();
    Some((name, line))
}

/// Every Codex start-up failure in a block of text (stderr).
pub fn codex_failures(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if let Some((n, e)) = codex_failure(line) {
            if !out.iter().any(|(x, _)| *x == n) {
                out.push((n, e));
            }
        }
    }
    out
}

/// MCP servers in Codex's `config.toml` (`[mcp_servers.<name>]`).
pub fn codex_configured() -> Vec<McpServer> {
    let Some(home) = super::models::codex_home() else { return vec![] };
    let Ok(text) = std::fs::read_to_string(home.join("config.toml")) else { return vec![] };
    codex_servers_from_toml(&text)
}

fn codex_servers_from_toml(text: &str) -> Vec<McpServer> {
    let Ok(doc) = text.parse::<toml::Table>() else { return vec![] };
    let Some(servers) = doc.get("mcp_servers").and_then(|v| v.as_table()) else { return vec![] };
    servers
        .iter()
        .map(|(name, v)| {
            let enabled = v.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true);
            let detail = v.get("url").and_then(|u| u.as_str()).map(String::from).or_else(|| {
                let cmd = v.get("command").and_then(|c| c.as_str())?;
                let args: Vec<&str> = v.get("args").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
                Some(std::iter::once(cmd).chain(args).collect::<Vec<_>>().join(" "))
            });
            McpServer { name: name.clone(), status: if enabled { "configured" } else { "disabled" }.into(), detail, ..Default::default() }
        })
        .collect()
}

/// Lines of `claude mcp list`: `name: command-or-url - ✓ Connected`.
fn parse_claude_list(out: &str) -> Vec<McpServer> {
    out.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (head, state) = line.rsplit_once(" - ")?;
            let (name, detail) = head.split_once(": ")?;
            let st = state.to_ascii_lowercase();
            let status = if st.contains("connected") && !st.contains("fail") && !st.contains("not ") {
                "connected"
            } else if st.contains("auth") {
                "needs-auth"
            } else if st.contains("fail") || st.contains('✗') || st.contains("error") {
                "failed"
            } else if st.contains("pending") || st.contains("connecting") {
                "pending"
            } else if st.contains("disabled") {
                "disabled"
            } else {
                return None;
            };
            let error = (status == "failed" || status == "needs-auth").then(|| state.trim_start_matches(['✓', '✗', '⚠', ' ']).trim().to_string());
            Some(McpServer { name: name.trim().to_string(), status: status.into(), detail: Some(detail.trim().to_string()), error, tools: vec![] })
        })
        .collect()
}

/// `codex mcp list --json`: `[{ name, enabled, transport: { type, command, args, url } }]`.
fn parse_codex_list(out: &str) -> Option<Vec<McpServer>> {
    let v: Value = serde_json::from_str(out.trim()).ok()?;
    let list = v.as_array().or_else(|| v.get("servers").and_then(Value::as_array))?;
    Some(
        list.iter()
            .filter_map(|s| {
                let name = s.get("name").and_then(Value::as_str)?.to_string();
                let enabled = s.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                let t = s.get("transport").unwrap_or(s);
                let detail = t.get("url").and_then(Value::as_str).map(String::from).or_else(|| {
                    let cmd = t.get("command").and_then(Value::as_str)?;
                    let args: Vec<&str> = t.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                    Some(std::iter::once(cmd).chain(args).collect::<Vec<_>>().join(" "))
                });
                Some(McpServer { name, status: if enabled { "configured" } else { "disabled" }.into(), detail, ..Default::default() })
            })
            .collect(),
    )
}

const CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

async fn run_cli(bin: &str, cwd: &str, args: &[&str]) -> Result<(bool, String, String)> {
    let mut cmd = crate::proc::tokio_command(bin);
    cmd.current_dir(cwd).args(args).env_remove("CLAUDECODE").env_remove("CLAUDE_CODE_ENTRYPOINT");
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| format!("启动 {bin} 失败: {e}"))?;
    let out = tokio::time::timeout(CHECK_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| format!("{bin} {} 超时（{} 秒）", args.join(" "), CHECK_TIMEOUT.as_secs()))??;
    Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
}

/// Ask the CLI itself, in the session's directory.
pub async fn check(agent: &str, bin: &str, cwd: &str, previous: Option<&McpState>) -> Result<Vec<McpServer>> {
    let mut servers = if agent == "claude" {
        let (ok, out, err) = run_cli(bin, cwd, &["mcp", "list"]).await?;
        let list = parse_claude_list(&out);
        if list.is_empty() && !ok {
            let msg = if err.trim().is_empty() { out } else { err };
            return Err(format!("claude mcp list 失败: {}", msg.trim()).into());
        }
        list
    } else {
        match run_cli(bin, cwd, &["mcp", "list", "--json"]).await {
            Ok((true, out, _)) => parse_codex_list(&out).unwrap_or_else(codex_configured),
            _ => codex_configured(),
        }
    };
    // Keep the tools last seen during a turn (a check doesn't list them).
    if let Some(prev) = previous {
        for s in &mut servers {
            if let Some(p) = prev.servers.iter().find(|p| p.name == s.name) {
                if s.tools.is_empty() {
                    s.tools = p.tools.clone();
                }
                // Codex can't health-check: keep what the last turn found out.
                if agent == "codex" && s.status == "configured" && prev.source != "config" {
                    s.status = p.status.clone();
                    s.error = p.error.clone();
                }
            }
        }
    }
    Ok(servers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_init_servers_and_tools() {
        let v: Value = serde_json::from_str(
            r#"{"type":"system","subtype":"init","tools":["Bash","mcp__github__create_issue","mcp__plugin_x_y__go"],
               "mcp_servers":[{"name":"github","status":"connected"},{"name":"plugin:x:y","status":"connected"},{"name":"bad","status":"failed"}]}"#,
        )
        .unwrap();
        let s = from_claude_init(&v).unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].tools, vec!["create_issue"]);
        assert_eq!(s[1].tools, vec!["go"]);
        assert_eq!(s[2].status, "failed");
    }

    #[test]
    fn parses_claude_mcp_list() {
        let out = "Checking MCP server health...\n\ncontext7: npx -y @upstash/context7-mcp - ✓ Connected\nsentry: https://mcp.sentry.dev/mcp (HTTP) - ⚠ Needs authentication\nplugin:a:b: node x.js - ✗ Failed to connect\n";
        let s = parse_claude_list(out);
        assert_eq!(s.iter().map(|x| (x.name.as_str(), x.status.as_str())).collect::<Vec<_>>(), vec![
            ("context7", "connected"),
            ("sentry", "needs-auth"),
            ("plugin:a:b", "failed"),
        ]);
        assert_eq!(s[0].detail.as_deref(), Some("npx -y @upstash/context7-mcp"));
        assert!(parse_claude_list("No MCP servers configured. Use `claude mcp add` to add a server.").is_empty());
    }

    #[test]
    fn parses_codex_config_and_list() {
        let t = "model = \"x\"\n[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"-y\", \"docs\"]\n[mcp_servers.off]\nurl = \"https://a\"\nenabled = false\n";
        let s = codex_servers_from_toml(t);
        assert_eq!(s[0].detail.as_deref(), Some("npx -y docs"));
        assert_eq!(s[1].status, "disabled");
        let j = r#"[{"name":"docs","enabled":true,"transport":{"type":"stdio","command":"npx","args":["docs"]}}]"#;
        assert_eq!(parse_codex_list(j).unwrap()[0].detail.as_deref(), Some("npx docs"));
    }

    #[test]
    fn status_updates_match_normalised_names() {
        let mut st = McpState { servers: vec![McpServer { name: "plugin:x:y".into(), status: "pending".into(), ..Default::default() }], source: "turn".into(), updated_at: 0 };
        st.apply(McpUpdate::Status { name: "plugin_x_y".into(), status: Some("connected".into()), error: None, tool: Some("go".into()) }, 1);
        assert_eq!(st.servers.len(), 1);
        assert_eq!(st.servers[0].status, "connected");
        assert_eq!(st.servers[0].tools, vec!["go"]);
        let f = codex_failure("MCP client for `docs` failed to start: program not found").unwrap();
        assert_eq!(f.0, "docs");
    }
}
