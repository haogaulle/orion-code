//! Slash commands built into the agent CLIs themselves (`/compact`, `/init`,
//! `/review`…), as opposed to skills and prompt files found on disk.
//!
//! Claude Code runs its own commands in `-p` mode, so the message is passed
//! through unchanged; the list shown in the `/` menu is the one the CLI reports
//! in its `init` event (cached after the first turn), with a built-in fallback.
//! `codex exec` knows no slash commands at all, so the useful ones are mapped
//! to what the non-interactive CLI can do, and the rest get an explanation
//! instead of being sent to the model as plain text.

use super::skills::Skill;
use std::collections::HashSet;

/// Claude Code commands that work in `-p` mode, shown before the CLI has
/// reported its own list, and descriptions for names it reports.
const CLAUDE: &[(&str, &str)] = &[
    ("compact", "压缩对话上下文（可附加保留重点的说明）"),
    ("context", "查看上下文用量"),
    ("init", "分析项目并生成 CLAUDE.md"),
    ("review", "审查代码改动"),
    ("code-review", "审查代码改动"),
    ("security-review", "对当前分支的改动做安全审查"),
    ("simplify", "检查并简化改动过的代码"),
    ("usage", "查看用量"),
    ("cost", "查看本会话费用"),
    ("model", "查看或切换模型（/model <名称>）"),
    ("effort", "设置推理强度"),
    ("mcp", "查看 MCP 服务器"),
    ("recap", "总结本次会话"),
    ("clear", "清空对话历史"),
    ("rename", "重命名 Claude Code 会话"),
    ("insights", "生成使用情况报告"),
    ("output-style", "设置输出风格"),
    ("fast", "切换快速模式"),
    ("doctor", "检查 Claude Code 安装与配置"),
];

/// Commands the Claude CLI reports that only make sense interactively or
/// would change the CLI's own settings from here; hidden from the menu.
const CLAUDE_HIDDEN: &[&str] = &["color", "config", "focus", "import", "reload-plugins", "reload-skills", "team-onboarding", "list-agents"];

/// Codex TUI commands, with what this app does for each.
const CODEX: &[(&str, &str)] = &[
    ("init", "分析项目并生成 AGENTS.md"),
    ("review", "代码审查（codex exec review）：无参数审查未提交改动，参数作为审查要求"),
    ("status", "查看本会话的模型、线程 ID 与 Token 用量"),
    ("compact", "codex exec 不支持；Codex 会在上下文接近上限时自动压缩"),
    ("model", "请用输入框下方的模型选择器切换"),
    ("diff", "请查看右侧改动面板"),
    ("new", "请新建会话"),
];

/// What a Codex turn starting with `/name` turns into.
#[derive(Debug, PartialEq)]
pub enum CodexTurn {
    /// Send this prompt instead.
    Prompt(String),
    /// Run `codex exec review`; `None` reviews uncommitted changes.
    Review(Option<String>),
    /// Answer locally with the session's status.
    Status,
    /// Not available in `codex exec`: answer with this explanation.
    Unsupported(String),
}

/// Codex's own `/init` instructions, in substance.
const CODEX_INIT: &str = "Generate a file named AGENTS.md that serves as a contributor guide for this repository. \
Explore the repository first (layout, build and test commands, coding conventions, commit history), then write a concise, \
well-organised Markdown document (roughly 200-400 words) with these sections where they apply: Project Structure & Module \
Organization; Build, Test, and Development Commands (with the actual commands and what they do); Coding Style & Naming \
Conventions; Testing Guidelines; Commit & Pull Request Guidelines (inferred from the git history); and any security or \
configuration tips. Keep it specific to this repository and use short, imperative instructions. If AGENTS.md already exists, \
improve it rather than starting over.";

/// `(name, args)` of a message starting with `/name`.
pub fn split(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim_start().strip_prefix('/')?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..end];
    (!name.is_empty()).then(|| (name, rest[end..].trim()))
}

pub fn codex(name: &str, args: &str) -> Option<CodexTurn> {
    let args = Some(args.to_string()).filter(|a| !a.is_empty());
    Some(match name {
        "init" => CodexTurn::Prompt(match args {
            Some(a) => format!("{CODEX_INIT}\n\nAdditional instructions: {a}"),
            None => CODEX_INIT.to_string(),
        }),
        "review" => CodexTurn::Review(args),
        "status" => CodexTurn::Status,
        "compact" => CodexTurn::Unsupported("Codex 的非交互模式（codex exec）不提供 /compact。Codex 会在上下文接近上限时自动压缩；也可以新建会话重新开始。".into()),
        "model" => CodexTurn::Unsupported("请用输入框下方的模型选择器切换模型，下一轮对话生效。".into()),
        "approvals" | "permissions" => CodexTurn::Unsupported("请用输入框下方的权限选择器调整权限，下一轮对话生效。".into()),
        "diff" => CodexTurn::Unsupported("本会话的改动显示在右侧改动面板中，点击文件可查看 diff。".into()),
        "new" | "clear" => CodexTurn::Unsupported("请在会话列表中新建会话。".into()),
        "mention" => CodexTurn::Unsupported("可直接在消息里写文件路径，或用 📎 添加附件。".into()),
        "undo" | "resume" | "fork" | "mcp" | "logout" | "quit" | "exit" | "feedback" | "personality" | "experimental"
        | "skills" | "statusline" | "ps" | "rollout" | "agent" | "collab" | "plan" | "debug-config" => {
            CodexTurn::Unsupported(format!("/{name} 是 Codex 交互界面（TUI）的命令，codex exec 不支持；请在终端中运行 codex 使用。"))
        }
        _ => return None,
    })
}

fn entry(name: &str, description: &str, source: &str) -> Skill {
    Skill {
        name: name.into(),
        description: description.into(),
        path: String::new(),
        dir: String::new(),
        kind: "builtin".into(),
        scope: "cli".into(),
        source: source.into(),
    }
}

/// Built-in commands for the `/` menu, leaving out names already taken by a
/// skill or command found on disk. `reported` is the Claude CLI's own list.
pub fn list(agent: &str, reported: &[String], taken: &HashSet<String>) -> Vec<Skill> {
    let mut out = Vec::new();
    if agent == "claude" {
        let desc = |n: &str| CLAUDE.iter().find(|c| c.0 == n).map(|c| c.1);
        if reported.is_empty() {
            out.extend(CLAUDE.iter().filter(|c| c.0 != "cost" && c.0 != "review").map(|(n, d)| entry(n, d, "Claude Code")));
        } else {
            for n in reported {
                if CLAUDE_HIDDEN.contains(&n.as_str()) {
                    continue;
                }
                out.push(entry(n, desc(n).unwrap_or("Claude Code 内置命令/技能"), "Claude Code"));
            }
        }
    } else {
        out.extend(CODEX.iter().map(|(n, d)| entry(n, d, "Codex")));
    }
    let mut seen = HashSet::new();
    out.retain(|s| !taken.contains(&s.name) && seen.insert(s.name.clone()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_command() {
        assert_eq!(split("  /review focus on auth "), Some(("review", "focus on auth")));
        assert_eq!(split("/compact"), Some(("compact", "")));
        assert_eq!(split("/ x"), None);
        assert_eq!(split("no"), None);
    }

    #[test]
    fn maps_codex_commands() {
        assert_eq!(codex("review", ""), Some(CodexTurn::Review(None)));
        assert_eq!(codex("review", "auth only"), Some(CodexTurn::Review(Some("auth only".into()))));
        assert!(matches!(codex("init", ""), Some(CodexTurn::Prompt(p)) if p.contains("AGENTS.md")));
        assert!(matches!(codex("compact", ""), Some(CodexTurn::Unsupported(_))));
        assert_eq!(codex("my-prompt", ""), None);
    }

    #[test]
    fn lists_reported_claude_commands_without_duplicates() {
        let taken: HashSet<String> = ["deep-research".to_string()].into();
        let reported: Vec<String> = ["compact", "deep-research", "color", "compact"].iter().map(|s| s.to_string()).collect();
        let l = list("claude", &reported, &taken);
        assert_eq!(l.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["compact"]);
        assert!(!list("claude", &[], &taken).is_empty());
        assert!(list("codex", &[], &taken).iter().any(|s| s.name == "review"));
    }
}
