//! Ask the user's agent CLI (read-only, no session) which commands start a
//! repository's project, e.g. `npm run dev` or `cargo run`.

use crate::bail;
use crate::error::Result;
use crate::store::{new_id, RunConfig};
use serde::Deserialize;
use std::path::Path;

/// Files that tell how a project is built and started, read into the prompt.
const MANIFESTS: &[&str] = &[
    "package.json",
    "deno.json",
    "deno.jsonc",
    "Cargo.toml",
    "pyproject.toml",
    "setup.py",
    "requirements.txt",
    "Pipfile",
    "manage.py",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "Gemfile",
    "composer.json",
    "mix.exs",
    "pubspec.yaml",
    "CMakeLists.txt",
    "Makefile",
    "makefile",
    "justfile",
    "Justfile",
    "Taskfile.yml",
    "Procfile",
    "docker-compose.yml",
    "docker-compose.yaml",
    "compose.yml",
    "compose.yaml",
    "Dockerfile",
    "tauri.conf.json",
    ".nvmrc",
    ".python-version",
    ".tool-versions",
    ".env.example",
];
/// Their presence alone is telling (package manager, toolchain).
const MARKERS: &[&str] = &["pnpm-lock.yaml", "yarn.lock", "package-lock.json", "bun.lockb", "bun.lock", "uv.lock", "poetry.lock", "Cargo.lock", "*.sln", "*.csproj"];
const READMES: &[&str] = &["README.md", "README", "README.rst", "README.txt", "readme.md"];
const SKIP_DIRS: &[&str] = &["node_modules", "target", "dist", "build", "out", "vendor", "venv", ".venv", "__pycache__", "coverage"];

const MAX_FILE: usize = 5_000;
const MAX_README: usize = 6_000;
const MAX_TOTAL: usize = 60_000;
/// Subfolders whose manifests are read (monorepos, `frontend/` + `backend/`, `src-tauri/`).
const MAX_SUBDIRS: usize = 40;

fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut cut = max;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}\n[... truncated ...]\n", &text[..cut])
}

fn visible_dirs(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.') && !SKIP_DIRS.contains(&n.as_str()))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn listing(dir: &Path) -> String {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) { format!("{n}/") } else { n }
                })
                .filter(|n| n != ".git/" && n != ".git")
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names.join("\n")
}

fn marker_hit(names: &[String], pat: &str) -> Option<String> {
    match pat.strip_prefix('*') {
        Some(ext) => names.iter().find(|n| n.ends_with(ext)).cloned(),
        None => names.iter().find(|n| *n == pat).cloned(),
    }
}

/// The repository's layout and build files as text for the prompt.
pub fn collect_context(repo: &Path) -> Result<String> {
    if !repo.is_dir() {
        bail!("目录不存在：{}", repo.display());
    }
    let mut out = format!("<root_listing>\n{}\n</root_listing>\n", listing(repo));
    let mut dirs = vec![String::new()];
    dirs.extend(visible_dirs(repo).into_iter().take(MAX_SUBDIRS));
    for d in &dirs {
        let here = if d.is_empty() { repo.to_path_buf() } else { repo.join(d) };
        let names: Vec<String> = std::fs::read_dir(&here)
            .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        let rel = |n: &str| if d.is_empty() { n.to_string() } else { format!("{d}/{n}") };
        let markers: Vec<String> = MARKERS.iter().filter_map(|m| marker_hit(&names, m)).map(|n| rel(&n)).collect();
        if !markers.is_empty() {
            out.push_str(&format!("<present>{}</present>\n", markers.join(", ")));
        }
        if d.is_empty() {
            // The root README, whichever spelling it has.
            if let Some(r) = READMES.iter().find(|r| names.iter().any(|n| n == *r)) {
                if let Ok(t) = std::fs::read_to_string(here.join(r)) {
                    out.push_str(&format!("<file path=\"{r}\">\n{}</file>\n", clip(&t, MAX_README)));
                }
            }
        }
        for name in MANIFESTS.iter().filter(|m| names.iter().any(|n| n == *m)) {
            let Ok(t) = std::fs::read_to_string(here.join(name)) else { continue };
            out.push_str(&format!("<file path=\"{}\">\n{}</file>\n", rel(name), clip(&t, MAX_FILE)));
            if out.len() > MAX_TOTAL {
                out.push_str("[... more files omitted ...]\n");
                return Ok(out);
            }
        }
    }
    Ok(out)
}

fn shell_hint(shell_setting: &str) -> String {
    let s = shell_setting.trim();
    if !s.is_empty() {
        return format!("the user's terminal shell is `{s}`");
    }
    if cfg!(windows) {
        "the terminal is PowerShell on Windows (pwsh, or Windows PowerShell 5.1 when pwsh is missing): use `;` instead of `&&` to chain commands, and `$env:NAME=\"value\"; cmd` to set environment variables".into()
    } else if cfg!(target_os = "macos") {
        "the terminal is the user's login shell on macOS (usually zsh)".into()
    } else {
        "the terminal is the user's login shell on Linux (usually bash)".into()
    }
}

pub fn build_prompt(context: &str, shell_setting: &str) -> String {
    format!(
        "You suggest the commands a developer types in a terminal to start this project locally.\n\n\
         The repository is the current working directory. Its top-level layout and build files are below; \
         you may read other files if you need to, but do not run, install or change anything.\n\n\
         Rules:\n\
         - Suggest 1 to 5 commands, the most useful first: usually the dev server / app itself, then e.g. a watch build, tests or a production preview. Skip commands nobody starts by hand.\n\
         - Each command runs in a new terminal, in its `cwd` (a folder relative to the repository root, \"\" for the root); {shell}.\n\
         - Use the package manager the lock files show (pnpm, yarn, bun, npm, uv, poetry …) and the scripts the project defines, rather than inventing new ones.\n\
         - If dependencies must be installed first, put the install step in the same command before the start step.\n\
         - Give each a short name in the language of the README (e.g. \"Dev server\", \"开发服务器\").\n\n\
         Reply with a JSON array only, no prose and no code fences, like:\n\
         [{{\"name\": \"Dev server\", \"command\": \"npm run dev\", \"cwd\": \"\"}}]\n\n\
         {context}\n\
         Now reply with the JSON array.",
        shell = shell_hint(shell_setting),
    )
}

#[derive(Deserialize)]
struct Suggested {
    #[serde(default)]
    name: String,
    #[serde(default)]
    command: String,
    #[serde(default)]
    cwd: Option<String>,
}

/// A repository-relative folder, or None when it points outside the repository.
pub fn clean_cwd(cwd: &str) -> Option<String> {
    let c = cwd.trim().replace('\\', "/");
    if c.starts_with('/') || c.chars().nth(1) == Some(':') {
        return None;
    }
    let mut parts = Vec::new();
    for p in c.split('/') {
        match p {
            "" | "." => {}
            ".." => return None,
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

/// Read the agent's answer: a JSON array of `{name, command, cwd}`, possibly wrapped in prose or fences.
pub fn parse_answer(text: &str) -> Result<Vec<RunConfig>> {
    let (Some(a), Some(b)) = (text.find('['), text.rfind(']')) else {
        bail!("Agent 没有返回命令列表：{}", clip(text.trim(), 300));
    };
    if b < a {
        bail!("Agent 没有返回命令列表：{}", clip(text.trim(), 300));
    }
    let list: Vec<Suggested> = serde_json::from_str(&text[a..=b]).map_err(|e| format!("无法解析 Agent 返回的命令列表（{e}）：{}", clip(text.trim(), 300)))?;
    let out: Vec<RunConfig> = list
        .into_iter()
        .filter(|s| !s.command.trim().is_empty())
        .map(|s| {
            let command = s.command.trim().to_string();
            let name = if s.name.trim().is_empty() { command.lines().next().unwrap_or_default().to_string() } else { s.name.trim().to_string() };
            RunConfig { id: new_id(), name, command, cwd: s.cwd.as_deref().and_then(clean_cwd).unwrap_or_default() }
        })
        .collect();
    if out.is_empty() {
        bail!("Agent 没有找到启动项目的命令");
    }
    Ok(out)
}

pub struct GenerateInput<'a> {
    pub task_id: String,
    pub repo: String,
    pub agent: &'a str,
    pub bin: &'a str,
    pub shell: &'a str,
}

pub async fn generate(input: GenerateInput<'_>) -> Result<Vec<RunConfig>> {
    let repo = input.repo.clone();
    let context = crate::error::blocking(move || collect_context(Path::new(&repo))).await?;
    let answer = super::oneshot::run(super::oneshot::OneShot {
        task_id: &input.task_id,
        cwd: &input.repo,
        agent: input.agent,
        bin: input.bin,
        model: None,
        prompt: build_prompt(&context, input.shell),
        what: "生成运行命令",
    })
    .await?;
    parse_answer(&answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fenced_json_and_cleans_cwd() {
        let text = "Here you go:\n```json\n[{\"name\":\"Dev\",\"command\":\"pnpm dev\",\"cwd\":\"./web/\"},\
                    {\"name\":\"\",\"command\":\"cargo run\"},{\"name\":\"bad\",\"command\":\"  \"},\
                    {\"name\":\"Up\",\"command\":\"make\",\"cwd\":\"../x\"}]\n```";
        let r = parse_answer(text).unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!((r[0].name.as_str(), r[0].command.as_str(), r[0].cwd.as_str()), ("Dev", "pnpm dev", "web"));
        assert_eq!((r[1].name.as_str(), r[1].cwd.as_str()), ("cargo run", ""));
        assert_eq!(r[2].cwd, "");
        assert!(parse_answer("no idea").is_err());
        assert!(parse_answer("[]").is_err());
    }

    #[test]
    fn cwd_must_stay_inside() {
        assert_eq!(clean_cwd("a\\b/"), Some("a/b".into()));
        assert_eq!(clean_cwd("."), Some("".into()));
        assert_eq!(clean_cwd("/etc"), None);
        assert_eq!(clean_cwd("C:/x"), None);
        assert_eq!(clean_cwd("a/../b"), None);
    }

    #[test]
    fn context_reads_manifests_in_root_and_subfolders() {
        let dir = std::env::temp_dir().join(format!("orion-runcmd-{}", new_id()));
        std::fs::create_dir_all(dir.join("web")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        std::fs::write(dir.join("README.md"), "# Demo\n").unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(dir.join("web/package.json"), "{\"scripts\":{\"dev\":\"vite\"}}").unwrap();
        std::fs::write(dir.join("web/pnpm-lock.yaml"), "").unwrap();
        std::fs::write(dir.join("node_modules/x/package.json"), "{}").unwrap();
        let ctx = collect_context(&dir).unwrap();
        assert!(ctx.contains("# Demo"));
        assert!(ctx.contains("<file path=\"Cargo.toml\">"));
        assert!(ctx.contains("<file path=\"web/package.json\">"));
        assert!(ctx.contains("web/pnpm-lock.yaml"));
        assert!(!ctx.contains("node_modules/x"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
