//! Run the user's agent CLI once, read-only and with no session, and return
//! its final answer. Used for AI commit messages and run-command generation.

use super::claude;
use super::item::{Item, Out, Parser};
use crate::bail;
use crate::error::Result;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const TIMEOUT: Duration = Duration::from_secs(300);

fn cancels() -> &'static Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>> {
    static C: OnceLock<Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Stop a running one-shot task. Returns whether one was running.
pub fn cancel(task_id: &str) -> bool {
    cancels().lock().remove(task_id).map(|tx| tx.send(()).is_ok()).unwrap_or(false)
}

pub struct OneShot<'a> {
    pub task_id: &'a str,
    /// Working directory of the CLI.
    pub cwd: &'a str,
    /// "claude" | "codex"
    pub agent: &'a str,
    pub bin: &'a str,
    /// Empty or `None` uses the CLI's default.
    pub model: Option<String>,
    pub prompt: String,
    /// What is being done, for error messages ("生成提交信息").
    pub what: &'a str,
}

/// The last non-empty assistant text of the run.
pub async fn run(input: OneShot<'_>) -> Result<String> {
    let model = input.model.filter(|m| !m.trim().is_empty());
    let mut cmd = crate::proc::tokio_command(input.bin);
    cmd.current_dir(input.cwd);
    cmd.env_remove("CLAUDECODE").env_remove("CLAUDE_CODE_ENTRYPOINT");
    let mut parser: Box<dyn Parser> = if input.agent == "claude" {
        cmd.args(["-p", "--output-format", "stream-json", "--verbose", "--permission-mode", "plan"]);
        if let Some(m) = &model {
            cmd.args(["--model", m]);
        }
        // Plain `-p`: the prompt goes in as text, so the parser's start() is not used.
        Box::new(claude::ClaudeParser::new(input.cwd.to_string(), String::new()))
    } else {
        cmd.args(["exec", "--skip-git-repo-check", "--json", "-c", "sandbox_mode=\"read-only\"", "-c", "approval_policy=\"never\""]);
        if let Some(m) = &model {
            cmd.args(["-m", m]);
        }
        cmd.arg("-");
        Box::new(ExecText)
    };
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let name = if input.agent == "claude" { "Claude Code" } else { "Codex" };
    let mut child = cmd.spawn().map_err(|e| format!("启动 {name} 失败（{}）: {e}", input.bin))?;
    if let Some(mut stdin) = child.stdin.take() {
        let prompt = input.prompt;
        tokio::spawn(async move {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }
    let mut stderr = child.stderr.take().unwrap();
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        String::from_utf8_lossy(&buf).into_owned()
    });

    let (tx, mut rx) = tokio::sync::oneshot::channel();
    cancels().lock().insert(input.task_id.to_string(), tx);
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    // Assistant texts in order, upserted by item id; the last one is the answer.
    let mut texts: Vec<(String, String)> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut collect = |outs: Vec<Out>| {
        for o in outs {
            if let Out::Item(item) = o {
                match item.kind.as_str() {
                    "assistant" => {
                        let t = item.text.unwrap_or_default();
                        match texts.iter_mut().find(|(id, _)| *id == item.id) {
                            Some(e) => e.1 = t,
                            None => texts.push((item.id, t)),
                        }
                    }
                    "notice" if item.level.as_deref() == Some("error") => errors.extend(item.text),
                    _ => {}
                }
            }
        }
    };
    let deadline = tokio::time::sleep(TIMEOUT);
    tokio::pin!(deadline);
    let mut stopped: Option<&str> = None;
    loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(l)) => {
                    let l = l.trim();
                    if !l.is_empty() {
                        collect(parser.feed(l));
                    }
                }
                _ => break,
            },
            _ = &mut rx => {
                stopped = Some("已取消");
                break;
            }
            _ = &mut deadline => {
                stopped = Some("生成超时");
                break;
            }
        }
    }
    if stopped.is_some() {
        let _ = child.start_kill();
    }
    let status = child.wait().await;
    cancels().lock().remove(input.task_id);
    let stderr = stderr_task.await.unwrap_or_default();
    if let Some(why) = stopped {
        bail!("{why}");
    }

    match texts.into_iter().rev().map(|(_, t)| t).find(|t| !t.trim().is_empty()) {
        Some(a) => Ok(a),
        None => {
            let detail = errors.last().cloned().filter(|e| !e.trim().is_empty()).unwrap_or_else(|| {
                let tail: String = stderr.trim().chars().rev().take(2000).collect::<Vec<_>>().into_iter().rev().collect();
                if tail.is_empty() {
                    let code = status.ok().and_then(|s| s.code()).map(|c| c.to_string()).unwrap_or_else(|| "?".into());
                    format!("没有返回内容 (exit {code})")
                } else {
                    tail
                }
            });
            bail!("{name} {}失败: {detail}", input.what)
        }
    }
}

/// Reads what a one-shot run needs from `codex exec --json`: the agent's
/// messages and errors.
struct ExecText;

impl Parser for ExecText {
    fn feed(&mut self, line: &str) -> Vec<Out> {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            return vec![];
        };
        let str_at = |p: &str| v.pointer(p).and_then(serde_json::Value::as_str).unwrap_or("").to_string();
        match str_at("/type").as_str() {
            "item.completed" if matches!(str_at("/item/type").as_str(), "agent_message" | "assistant_message") => {
                vec![Out::Item(Item::text(str_at("/item/id"), "assistant", str_at("/item/text")))]
            }
            "turn.failed" => vec![Out::Item(Item::notice("error", str_at("/error/message")))],
            "error" => {
                let msg = str_at("/message");
                if msg.starts_with("Reconnecting") || msg.starts_with("Falling back") {
                    vec![]
                } else {
                    vec![Out::Item(Item::notice("error", msg))]
                }
            }
            _ => vec![],
        }
    }

    fn finish(&mut self, _cancelled: bool) -> Vec<Out> {
        vec![]
    }

    fn completed(&self) -> bool {
        false
    }
}
