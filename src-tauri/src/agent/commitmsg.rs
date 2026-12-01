//! Generate a commit message for a repository's working-tree changes by
//! running the user's chosen agent CLI once, read-only, with no session.

use super::item::{Out, Parser};
use super::{claude, codex};
use crate::bail;
use crate::error::Result;
use crate::git::git;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// Used when the user's system prompt in Settings is empty.
pub const DEFAULT_PROMPT: &str = "\
You write git commit messages.

Given the changes below, write one commit message that describes them:
- First line: a concise summary in the imperative mood, at most 72 characters, no trailing period.
- If the change is not trivial, add a blank line and then a short body that explains what changed and why, wrapped at 72 characters. Use \"- \" bullets for several distinct changes.
- Match the language and conventions (e.g. Conventional Commits prefixes) of the recent commits listed below. If there are none, write in English without a prefix.
- Do not mention file names unless they help, and do not invent motivation the diff does not show.

Reply with the commit message only: no explanations, no quotes, no Markdown code fences.";

/// Total characters of diff text handed to the agent.
const MAX_DIFF: usize = 60_000;
/// Per untracked file.
const MAX_NEW_FILE: usize = 6_000;
const TIMEOUT: Duration = Duration::from_secs(300);

fn cancels() -> &'static Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>> {
    static C: OnceLock<Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Stop a running generation. Returns whether one was running.
pub fn cancel(task_id: &str) -> bool {
    cancels().lock().remove(task_id).map(|tx| tx.send(()).is_ok()).unwrap_or(false)
}

fn push_clipped(out: &mut String, text: &str, budget: usize) -> bool {
    let room = budget.saturating_sub(out.len());
    if text.len() <= room {
        out.push_str(text);
        return true;
    }
    let mut cut = room;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    out.push_str(&text[..cut]);
    out.push_str("\n[... diff truncated ...]\n");
    false
}

/// Everything a commit would take in, described as text, without touching
/// the index: all changes (`git add -A`), or only `files` when given.
pub fn collect_context(repo: &Path, files: Option<&[String]>) -> Result<String> {
    let has_head = crate::git::has_head(repo);
    // Literal pathspecs limiting each query to the selection.
    let spec: Vec<String> = files.unwrap_or_default().iter().map(|f| format!(":(literal){f}")).collect();
    let q = |base: &[&str]| -> Result<String> {
        let mut args: Vec<&str> = base.to_vec();
        if files.is_some() {
            args.push("--");
            args.extend(spec.iter().map(String::as_str));
        }
        git(repo, &args)
    };
    if files.is_some_and(|f| f.is_empty()) {
        bail!("没有选择要提交的文件");
    }
    let status = q(&["status", "--porcelain=v1", "--untracked-files=all"])?;
    if status.trim().is_empty() {
        bail!("没有需要提交的改动");
    }
    let branch = crate::git::current_branch(repo).unwrap_or_else(|| "(detached)".into());
    let recent = if has_head { git(repo, &["log", "-n", "10", "--no-merges", "--format=%s"]).unwrap_or_default() } else { String::new() };

    // Tracked changes, staged and unstaged together.
    let (stat, diff) = if has_head {
        (
            q(&["diff", "HEAD", "--stat=120", "--no-color"]).unwrap_or_default(),
            q(&["diff", "HEAD", "--no-color", "--no-ext-diff", "-U3"]).unwrap_or_default(),
        )
    } else {
        (
            q(&["diff", "--cached", "--stat=120", "--no-color"]).unwrap_or_default(),
            q(&["diff", "--cached", "--no-color", "--no-ext-diff", "-U3"]).unwrap_or_default(),
        )
    };

    let mut body = String::new();
    let mut room = push_clipped(&mut body, &diff, MAX_DIFF);
    let untracked = q(&["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
    for f in untracked.lines().filter(|l| !l.is_empty()) {
        let header = format!("\n--- new file: {f}\n");
        let content = match std::fs::read(repo.join(f)) {
            Ok(bytes) if bytes.contains(&0) => "[binary file]\n".to_string(),
            Ok(bytes) => {
                let s = String::from_utf8_lossy(&bytes);
                let mut cut = s.len().min(MAX_NEW_FILE);
                while !s.is_char_boundary(cut) {
                    cut -= 1;
                }
                if cut < s.len() { format!("{}\n[... truncated ...]\n", &s[..cut]) } else { s.into_owned() }
            }
            Err(_) => "[unreadable]\n".to_string(),
        };
        if !room || !push_clipped(&mut body, &(header + &content), MAX_DIFF) {
            room = false;
            // Still name the remaining new files.
            body.push_str(&format!("(new file: {f})\n"));
        }
    }

    Ok(format!(
        "<branch>{branch}</branch>\n\n<recent_commits>\n{}</recent_commits>\n\n<status>\n{status}</status>\n\n<diffstat>\n{stat}</diffstat>\n\n<diff>\n{body}</diff>\n",
        if recent.trim().is_empty() { "(none)\n".to_string() } else { recent },
    ))
}

fn build_prompt(system_prompt: &str, context: &str) -> String {
    let sp = system_prompt.trim();
    let sp = if sp.is_empty() { DEFAULT_PROMPT } else { sp };
    format!(
        "<instructions>\n{sp}\n</instructions>\n\nDo not use any tools; everything you need is below.\n\n{context}\n\
         Now write the commit message for these changes, following the instructions above. Output only the commit message."
    )
}

/// Strip what models tend to wrap the message in.
pub fn clean(text: &str) -> String {
    let mut t = text.trim();
    if t.starts_with("```") {
        t = t.split_once('\n').map(|(_, rest)| rest).unwrap_or("");
        t = t.trim_end();
        t = t.strip_suffix("```").unwrap_or(t);
    }
    let t = t.trim();
    let t = if t.len() >= 2 && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\''))) && !t[1..t.len() - 1].contains('\n') {
        &t[1..t.len() - 1]
    } else {
        t
    };
    t.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim().to_string()
}

pub struct GenerateInput<'a> {
    pub task_id: String,
    pub repo: String,
    pub agent: &'a str,
    pub bin: &'a str,
    pub model: Option<String>,
    pub system_prompt: &'a str,
    /// Describe only these paths; all changes when `None`.
    pub files: Option<Vec<String>>,
}

pub async fn generate(input: GenerateInput<'_>) -> Result<String> {
    let repo = input.repo.clone();
    let files = input.files.clone();
    let context = crate::error::blocking(move || collect_context(Path::new(&repo), files.as_deref())).await?;
    let prompt = build_prompt(input.system_prompt, &context);
    let model = input.model.filter(|m| !m.trim().is_empty());

    let mut cmd = crate::proc::tokio_command(input.bin);
    cmd.current_dir(&input.repo);
    cmd.env_remove("CLAUDECODE").env_remove("CLAUDE_CODE_ENTRYPOINT");
    let mut parser: Box<dyn Parser> = if input.agent == "claude" {
        cmd.args(["-p", "--output-format", "stream-json", "--verbose", "--permission-mode", "plan"]);
        if let Some(m) = &model {
            cmd.args(["--model", m]);
        }
        Box::new(claude::ClaudeParser::new(input.repo.clone()))
    } else {
        cmd.args(["exec", "--skip-git-repo-check", "--json", "-c", "sandbox_mode=\"read-only\"", "-c", "approval_policy=\"never\""]);
        if let Some(m) = &model {
            cmd.args(["-m", m]);
        }
        cmd.arg("-");
        Box::new(codex::CodexParser::new(input.repo.clone()))
    };
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let name = if input.agent == "claude" { "Claude Code" } else { "Codex" };
    let mut child = cmd.spawn().map_err(|e| format!("启动 {name} 失败（{}）: {e}", input.bin))?;
    if let Some(mut stdin) = child.stdin.take() {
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
    cancels().lock().insert(input.task_id.clone(), tx);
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
    cancels().lock().remove(&input.task_id);
    let stderr = stderr_task.await.unwrap_or_default();
    if let Some(why) = stopped {
        bail!("{why}");
    }

    let answer = texts.iter().rev().map(|(_, t)| clean(t)).find(|t| !t.is_empty());
    match answer {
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
            bail!("{name} 生成提交信息失败: {detail}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_strips_fences_and_quotes() {
        assert_eq!(clean("```\nfeat: add x\n\n- body\n```\n"), "feat: add x\n\n- body");
        assert_eq!(clean("```text\nfix: y\n```"), "fix: y");
        assert_eq!(clean("  \"Fix typo\"  "), "Fix typo");
        assert_eq!(clean("Add a   \n\nbody line  "), "Add a\n\nbody line");
    }

    #[test]
    fn context_includes_tracked_and_untracked_changes() {
        let dir = std::env::temp_dir().join(format!("orion-commitmsg-{}", crate::store::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let g = |args: &[&str]| git(&dir, args).unwrap();
        g(&["init", "-q"]);
        g(&["config", "user.email", "t@example.com"]);
        g(&["config", "user.name", "t"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        g(&["add", "-A"]);
        g(&["commit", "-q", "-m", "Initial commit"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("b.txt"), "brand new\n").unwrap();
        let ctx = collect_context(&dir, None).unwrap();
        assert!(ctx.contains("Initial commit"));
        assert!(ctx.contains("+two"));
        assert!(ctx.contains("new file: b.txt"));
        assert!(ctx.contains("brand new"));
        // The index is left alone.
        assert!(g(&["diff", "--cached", "--name-only"]).trim().is_empty());
        // A selection narrows it to those files.
        let only_b = collect_context(&dir, Some(&["b.txt".to_string()])).unwrap();
        assert!(only_b.contains("brand new"));
        assert!(!only_b.contains("+two"));
        let only_a = collect_context(&dir, Some(&["a.txt".to_string()])).unwrap();
        assert!(only_a.contains("+two"));
        assert!(!only_a.contains("brand new"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
