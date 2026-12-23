//! Discovery of agent skills (`<dir>/<name>/SKILL.md`) and prompt commands
//! (`<dir>/<name>.md`) across the places the mainstream agent CLIs keep them,
//! and expansion of a leading `/name` in a message into instructions any agent
//! can follow (whether or not that CLI knows about the location natively).

use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    /// What the user types after `/`.
    pub name: String,
    pub description: String,
    /// SKILL.md (skills) or the command's markdown file.
    pub path: String,
    /// Folder holding the skill's other files.
    pub dir: String,
    /// "skill" | "command"
    pub kind: String,
    /// "project" | "user" | "plugin" | "custom" | "managed"
    pub scope: String,
    /// Where it was found, e.g. ".claude/skills".
    pub source: String,
}

#[derive(Clone, Copy)]
enum Kind {
    Skill,
    Command,
}

/// Project-relative folders, checked in every base folder of the scope.
const PROJECT_DIRS: &[(&str, Kind)] = &[
    (".claude/skills", Kind::Skill),
    (".claude/commands", Kind::Command),
    (".agents/skills", Kind::Skill),
    (".codex/skills", Kind::Skill),
    (".codex/prompts", Kind::Command),
    (".github/skills", Kind::Skill),
    (".github/prompts", Kind::Command),
    (".cursor/skills", Kind::Skill),
    (".cursor/commands", Kind::Command),
    (".opencode/skill", Kind::Skill),
    (".opencode/skills", Kind::Skill),
    (".opencode/command", Kind::Command),
    (".gemini/skills", Kind::Skill),
    (".gemini/commands", Kind::Command),
];

/// User-level folders, relative to the home directory (Codex's honour `$CODEX_HOME`).
fn user_dirs(home: &Path) -> Vec<(PathBuf, String, Kind)> {
    let codex = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex"));
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude"));
    let mut out = vec![
        (claude.join("skills"), "~/.claude/skills".into(), Kind::Skill),
        (claude.join("commands"), "~/.claude/commands".into(), Kind::Command),
        (home.join(".agents/skills"), "~/.agents/skills".into(), Kind::Skill),
        (codex.join("skills"), "~/.codex/skills".into(), Kind::Skill),
        (codex.join("prompts"), "~/.codex/prompts".into(), Kind::Command),
        (home.join(".copilot/skills"), "~/.copilot/skills".into(), Kind::Skill),
        (home.join(".cursor/skills"), "~/.cursor/skills".into(), Kind::Skill),
        (home.join(".cursor/commands"), "~/.cursor/commands".into(), Kind::Command),
        (home.join(".config/opencode/skill"), "~/.config/opencode/skill".into(), Kind::Skill),
        (home.join(".config/opencode/skills"), "~/.config/opencode/skills".into(), Kind::Skill),
        (home.join(".config/opencode/command"), "~/.config/opencode/command".into(), Kind::Command),
        (home.join(".gemini/skills"), "~/.gemini/skills".into(), Kind::Skill),
        (home.join(".gemini/commands"), "~/.gemini/commands".into(), Kind::Command),
        (home.join(".gemini/config/skills"), "~/.gemini/config/skills".into(), Kind::Skill),
        (home.join(".gemini/antigravity/skills"), "~/.gemini/antigravity/skills".into(), Kind::Skill),
    ];
    if cfg!(unix) {
        out.push((PathBuf::from("/etc/codex/skills"), "/etc/codex/skills".into(), Kind::Skill));
    }
    out
}

/// Independent library. An empty library must never fall back to host discovery.
pub fn managed(root: &Path) -> Vec<Skill> {
    let mut items = scan(&root.join("skills"), Kind::Skill, "managed", "skills", None);
    items.extend(scan(&root.join("commands"), Kind::Command, "managed", "commands", None));
    let mut seen = HashSet::new();
    items.retain(|s| seen.insert(s.name.clone()));
    items
}

pub fn managed_prompt(items: &[Skill], prompt: &str) -> String {
    let catalog: Vec<_> = items.iter().filter(|s| s.kind == "skill")
        .map(|s| serde_json::json!({"name": s.name, "description": s.description, "path": s.path}))
        .collect();
    format!("Orion Code manages skills for this turn. Use only skills in this list, ignoring any other skill catalogs or native slash commands. Read the listed SKILL.md before using a matching skill. Available skills: {}\n\n{}", serde_json::Value::Array(catalog), prompt)
}

/// Every skill visible from `bases` (the session's working folders), most
/// specific first: project folders (each base and its parents up to, not
/// including, the home folder), then user folders, `extra` folders, plugins.
/// The first skill with a given name wins.
pub fn list(bases: &[String], extra: &[String]) -> Vec<Skill> {
    let home = dirs::home_dir().unwrap_or_default();
    let mut out: Vec<Skill> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
    let mut add = |found: Vec<Skill>| {
        for s in found {
            if seen_names.insert(s.name.clone()) {
                out.push(s);
            }
        }
    };

    for base in project_bases(bases, &home) {
        for (rel, kind) in PROJECT_DIRS {
            let dir = base.join(rel);
            if seen_dirs.insert(dir.clone()) {
                add(scan(&dir, *kind, "project", rel, None));
            }
        }
    }
    for (dir, label, kind) in user_dirs(&home) {
        if seen_dirs.insert(dir.clone()) {
            add(scan(&dir, kind, "user", &label, None));
        }
    }
    for e in extra.iter().map(|e| e.trim()).filter(|e| !e.is_empty()) {
        let dir = expand_home(e, &home);
        if !seen_dirs.insert(dir.clone()) {
            continue;
        }
        if find_skill_md(&dir).is_some() {
            // The folder is itself one skill.
            add(read_skill(&dir, "custom", e, None).into_iter().collect());
        } else {
            add(scan(&dir, Kind::Skill, "custom", e, None));
            add(scan(&dir, Kind::Command, "custom", e, None));
        }
    }
    add(claude_plugins(&home));
    add(antigravity_plugins(&home));
    out
}

fn expand_home(p: &str, home: &Path) -> PathBuf {
    if p == "~" {
        home.to_path_buf()
    } else if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        home.join(rest)
    } else {
        PathBuf::from(p)
    }
}

/// Each base followed by its ancestors, stopping before the home folder (whose
/// dot-folders are the user-level ones) and the filesystem root.
fn project_bases(bases: &[String], home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for b in bases {
        let mut cur = Some(PathBuf::from(b));
        while let Some(p) = cur {
            if p.as_os_str().is_empty() || p == home || p.parent().is_none() {
                break;
            }
            if !out.contains(&p) {
                out.push(p.clone());
            }
            cur = p.parent().map(Path::to_path_buf);
        }
    }
    out
}

fn find_skill_md(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join("SKILL.md");
    if direct.is_file() {
        return Some(direct);
    }
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_file() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("skill.md")))
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
        Err(_) => return vec![],
    };
    v.sort();
    v
}

fn is_hidden(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'))
}

/// Skills: `<dir>/<name>/SKILL.md`, also one folder deeper (category folders).
/// Commands: `<dir>/<name>.md`, and `<dir>/<ns>/<name>.md` as `ns:name`.
fn scan(dir: &Path, kind: Kind, scope: &str, source: &str, prefix: Option<&str>) -> Vec<Skill> {
    if !dir.is_dir() {
        return vec![];
    }
    let mut out = Vec::new();
    match kind {
        Kind::Skill => {
            for p in sorted_entries(dir).into_iter().filter(|p| p.is_dir() && !is_hidden(p)) {
                if let Some(s) = read_skill(&p, scope, source, prefix) {
                    out.push(s);
                } else {
                    for q in sorted_entries(&p).into_iter().filter(|q| q.is_dir() && !is_hidden(q)) {
                        out.extend(read_skill(&q, scope, source, prefix));
                    }
                }
            }
        }
        Kind::Command => {
            for p in sorted_entries(dir) {
                if is_hidden(&p) {
                    continue;
                }
                if p.is_dir() {
                    let ns = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
                    for q in sorted_entries(&p) {
                        let pre = match prefix {
                            Some(x) => format!("{x}:{ns}"),
                            None => ns.clone(),
                        };
                        out.extend(read_command(&q, scope, source, Some(&pre)));
                    }
                } else {
                    out.extend(read_command(&p, scope, source, prefix));
                }
            }
        }
    }
    out
}

fn read_skill(dir: &Path, scope: &str, source: &str, prefix: Option<&str>) -> Option<Skill> {
    let file = find_skill_md(dir)?;
    let text = fs::read_to_string(&file).ok()?;
    let fm = frontmatter(&text);
    let folder = dir.file_name()?.to_str()?.to_string();
    let base = fm.get("name").filter(|n| valid_name(n)).cloned().unwrap_or(folder);
    Some(Skill {
        name: prefixed(prefix, &base),
        description: fm.get("description").cloned().unwrap_or_else(|| first_line(body(&text))),
        path: crate::proc::norm(file),
        dir: crate::proc::norm(dir.to_path_buf()),
        kind: "skill".into(),
        scope: scope.into(),
        source: source.into(),
    })
}

fn read_command(file: &Path, scope: &str, source: &str, prefix: Option<&str>) -> Option<Skill> {
    let ext = file.extension()?.to_str()?;
    // Gemini CLI writes commands as TOML; everyone else uses Markdown.
    if !(ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("toml")) || !file.is_file() {
        return None;
    }
    let mut stem = file.file_stem()?.to_str()?.to_string();
    // GitHub Copilot: `name.prompt.md`.
    if let Some(s) = stem.strip_suffix(".prompt") {
        stem = s.to_string();
    }
    if !valid_name(&stem) {
        return None;
    }
    let text = fs::read_to_string(file).ok()?;
    let description = if ext.eq_ignore_ascii_case("toml") {
        toml::from_str::<toml::Value>(&text).ok().and_then(|v| v.get("description").and_then(|d| d.as_str()).map(String::from)).unwrap_or_default()
    } else {
        frontmatter(&text).get("description").cloned().unwrap_or_else(|| first_line(body(&text)))
    };
    Some(Skill {
        name: prefixed(prefix, &stem),
        description,
        path: crate::proc::norm(file.to_path_buf()),
        dir: crate::proc::norm(file.parent()?.to_path_buf()),
        kind: "command".into(),
        scope: scope.into(),
        source: source.into(),
    })
}

fn prefixed(prefix: Option<&str>, name: &str) -> String {
    match prefix {
        Some(p) if !p.is_empty() => format!("{p}:{name}"),
        _ => name.to_string(),
    }
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 128 && !n.chars().any(|c| c.is_whitespace() || c == '/' || c == '\\')
}

fn first_line(s: &str) -> String {
    let line = s.lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or_default();
    line.chars().take(200).collect()
}

/// The text after a leading `---` frontmatter block.
pub fn body(text: &str) -> &str {
    let t = text.trim_start_matches('\u{feff}');
    let Some(rest) = t.strip_prefix("---") else { return t };
    let Some(nl) = rest.find('\n') else { return t };
    if !rest[..nl].trim().is_empty() {
        return t;
    }
    let after = &rest[nl + 1..];
    let mut pos = 0;
    for line in after.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return after[pos + line.len()..].trim_start_matches(['\r', '\n']);
        }
        pos += line.len();
    }
    t
}

/// Top-level scalar keys of a YAML frontmatter block (enough for `name` and
/// `description`, including folded `>` / literal `|` blocks).
pub fn frontmatter(text: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let t = text.trim_start_matches('\u{feff}');
    let mut lines = t.lines();
    if lines.next().map(str::trim) != Some("---") {
        return out;
    }
    let block: Vec<&str> = lines.take_while(|l| l.trim_end() != "---").collect();
    let mut i = 0;
    while i < block.len() {
        let line = block[i];
        i += 1;
        if line.starts_with([' ', '\t']) || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        let key = k.trim().to_string();
        let v = v.trim();
        let mut cont: Vec<&str> = Vec::new();
        while i < block.len() && (block[i].starts_with([' ', '\t']) || block[i].trim().is_empty()) {
            cont.push(block[i].trim());
            i += 1;
        }
        let value = if v.starts_with('|') {
            cont.join("\n").trim().to_string()
        } else if v.starts_with('>') || v.is_empty() {
            cont.iter().filter(|c| !c.is_empty()).copied().collect::<Vec<_>>().join(" ")
        } else {
            let mut s = v.to_string();
            for c in cont.iter().filter(|c| !c.is_empty()) {
                s.push(' ');
                s.push_str(c);
            }
            unquote(&s)
        };
        out.insert(key, value);
    }
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\''))) {
        let inner = &s[1..s.len() - 1];
        if s.starts_with('\'') {
            inner.replace("''", "'")
        } else {
            inner.replace("\\\"", "\"").replace("\\n", "\n")
        }
    } else {
        s.to_string()
    }
}

/// Claude Code plugins: the install paths recorded in `installed_plugins.json`,
/// otherwise every plugin folder under `~/.claude/plugins` (marketplace sources
/// excluded, since those are not installed). Named `plugin:skill`.
fn claude_plugins(home: &Path) -> Vec<Skill> {
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude"));
    let root = claude.join("plugins");
    if !root.is_dir() {
        return vec![];
    }
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(text) = fs::read_to_string(root.join("installed_plugins.json")) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            let plugins = v.get("plugins").unwrap_or(&v);
            if let Some(map) = plugins.as_object() {
                for (key, entry) in map {
                    let name = key.split('@').next().unwrap_or(key).to_string();
                    let entries: Vec<&serde_json::Value> = match entry {
                        serde_json::Value::Array(a) => a.iter().collect(),
                        other => vec![other],
                    };
                    for e in entries {
                        if let Some(p) = e.get("installPath").and_then(|p| p.as_str()) {
                            roots.push((name.clone(), PathBuf::from(p)));
                        }
                    }
                }
            }
        }
    }
    if roots.is_empty() {
        find_plugin_roots(&root, 0, &mut roots);
    }
    let mut out = Vec::new();
    for (name, dir) in roots {
        out.extend(scan(&dir.join("skills"), Kind::Skill, "plugin", &format!("plugin {name}"), Some(&name)));
        out.extend(scan(&dir.join("commands"), Kind::Command, "plugin", &format!("plugin {name}"), Some(&name)));
    }
    out
}

fn find_plugin_roots(dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    if depth > 5 {
        return;
    }
    if dir.join("skills").is_dir() || dir.join("commands").is_dir() || dir.join(".claude-plugin").is_dir() {
        let mut name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        // cache/<marketplace>/<plugin>/<version>/
        if name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            if let Some(p) = dir.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) {
                name = p.to_string();
            }
        }
        out.push((name, dir.to_path_buf()));
        return;
    }
    for p in sorted_entries(dir) {
        let n = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if p.is_dir() && !n.starts_with('.') && n != "marketplaces" && n != "data" {
            find_plugin_roots(&p, depth + 1, out);
        }
    }
}

/// Antigravity plugins installed under `~/.gemini/config/plugins/<plugin>/skills`.
fn antigravity_plugins(home: &Path) -> Vec<Skill> {
    let root = home.join(".gemini/config/plugins");
    if !root.is_dir() {
        return vec![];
    }
    let mut out = Vec::new();
    for p in sorted_entries(&root).into_iter().filter(|p| p.is_dir() && !is_hidden(p)) {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        if name.is_empty() {
            continue;
        }
        out.extend(scan(&p.join("skills"), Kind::Skill, "plugin", &format!("plugin {name}"), Some(&name)));
    }
    out
}

/// The prompt for a message whose first word is `/name` of a known skill or
/// command, and the skill's folder (so the agent may be allowed to read it).
pub fn expand(text: &str, skills: &[Skill]) -> Option<(String, Skill)> {
    let t = text.trim_start();
    let rest = t.strip_prefix('/')?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..end];
    let args = rest[end..].trim();
    let skill = skills.iter().find(|s| s.name == name)?;
    let prompt = if skill.kind == "command" {
        let raw = fs::read_to_string(&skill.path).ok()?;
        let template = if skill.path.to_ascii_lowercase().ends_with(".toml") {
            toml::from_str::<toml::Value>(&raw).ok()?.get("prompt")?.as_str()?.to_string()
        } else {
            body(&raw).to_string()
        };
        fill_template(&template, args)
    } else {
        let mut p = format!(
            "Use the \"{}\" skill for this request. Its instructions are in `{}`: read that file first and follow it. Paths it mentions are relative to `{}`.",
            skill.name, skill.path, skill.dir
        );
        if !args.is_empty() {
            p.push_str("\n\n");
            p.push_str(args);
        }
        p
    };
    Some((prompt, skill.clone()))
}

/// `$ARGUMENTS` / `{{args}}` take the whole argument string, `$1`..`$9` single
/// words; without any placeholder the arguments are appended.
fn fill_template(template: &str, args: &str) -> String {
    let words: Vec<&str> = args.split_whitespace().collect();
    let mut used = false;
    let mut out = String::with_capacity(template.len() + args.len());
    let mut chars = template.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '$' {
            let rest = &template[i + 1..];
            if rest.starts_with("ARGUMENTS") {
                out.push_str(args);
                used = true;
                for _ in 0.."ARGUMENTS".len() {
                    chars.next();
                }
                continue;
            }
            if let Some(d) = rest.chars().next().filter(|d| ('1'..='9').contains(d)) {
                let idx = d as usize - '1' as usize;
                out.push_str(words.get(idx).copied().unwrap_or(""));
                used = true;
                chars.next();
                continue;
            }
        }
        if c == '{' && template[i..].starts_with("{{args}}") {
            out.push_str(args);
            used = true;
            for _ in 0.."{{args}}".len() - 1 {
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    let mut out = out.trim().to_string();
    if !used && !args.is_empty() {
        out.push_str("\n\n");
        out.push_str(args);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter() {
        let t = "---\nname: pdf\ndescription: >\n  Work with PDFs.\n  Merge too.\nlicense: MIT\n---\n# Body\n";
        let fm = frontmatter(t);
        assert_eq!(fm.get("name").map(String::as_str), Some("pdf"));
        assert_eq!(fm.get("description").map(String::as_str), Some("Work with PDFs. Merge too."));
        assert_eq!(body(t), "# Body\n");
        let q = frontmatter("---\ndescription: \"Say \\\"hi\\\"\"\n---\n");
        assert_eq!(q.get("description").map(String::as_str), Some("Say \"hi\""));
        assert!(frontmatter("# no fm").is_empty());
        assert_eq!(body("no fm"), "no fm");
    }

    #[test]
    fn fills_templates() {
        assert_eq!(fill_template("Fix $ARGUMENTS now", "bug 12"), "Fix bug 12 now");
        assert_eq!(fill_template("Issue $1 by $2", "12 bob"), "Issue 12 by bob");
        assert_eq!(fill_template("Review {{args}}", "x"), "Review x");
        assert_eq!(fill_template("Review", "x"), "Review\n\nx");
        assert_eq!(fill_template("Cost $5", ""), "Cost");
    }

    #[test]
    fn managed_library_is_independent_and_skills_win_name_collisions() {
        let root = std::env::temp_dir().join(format!("orion-managed-{}", crate::store::new_id()));
        fs::create_dir_all(root.join(".agents/skills/local")).unwrap();
        fs::write(root.join(".agents/skills/local/SKILL.md"), "Local").unwrap();
        assert!(managed(&root).is_empty());
        fs::create_dir_all(root.join("skills/pdf")).unwrap();
        fs::write(root.join("skills/pdf/SKILL.md"), "Read PDFs").unwrap();
        fs::create_dir_all(root.join("commands")).unwrap();
        fs::write(root.join("commands/pdf.md"), "Duplicate").unwrap();
        fs::write(root.join("commands/fix.md"), "Fix $1").unwrap();
        let items = managed(&root);
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|s| s.scope == "managed"));
        assert!(expand("/local", &items).is_none());
        assert_eq!(expand("/pdf", &items).unwrap().1.kind, "skill");
        assert_eq!(expand("/fix bug", &items).unwrap().0, "Fix bug");
        let prompt = managed_prompt(&items, "help");
        assert!(prompt.contains("skills/pdf/SKILL.md") && prompt.ends_with("help"));
        assert!(!prompt.contains("fix.md"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scans_and_expands() {
        let root = std::env::temp_dir().join(format!("orion-skills-{}", crate::store::new_id()));
        let proj = root.join("proj");
        fs::create_dir_all(proj.join(".claude/skills/pdf")).unwrap();
        fs::write(proj.join(".claude/skills/pdf/SKILL.md"), "---\nname: pdf\ndescription: PDFs\n---\nbody").unwrap();
        fs::create_dir_all(proj.join(".agents/skills/cat/deploy")).unwrap();
        fs::write(proj.join(".agents/skills/cat/deploy/SKILL.md"), "# Deploy things\n").unwrap();
        fs::create_dir_all(proj.join(".claude/commands/git")).unwrap();
        fs::write(proj.join(".claude/commands/git/fix.md"), "---\ndescription: Fix\n---\nFix issue $ARGUMENTS").unwrap();
        fs::create_dir_all(proj.join(".github/prompts")).unwrap();
        fs::write(proj.join(".github/prompts/review.prompt.md"), "Review it").unwrap();
        // A duplicate name further from the project loses.
        fs::create_dir_all(root.join(".codex/skills/pdf")).unwrap();
        fs::write(root.join(".codex/skills/pdf/SKILL.md"), "---\nname: pdf\n---\n").unwrap();

        let skills = list(&[crate::proc::norm(proj.clone())], &[]);
        let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
        for n in ["pdf", "deploy", "git:fix", "review"] {
            assert!(names.contains(&n), "{n} missing from {names:?}");
        }
        let pdf = skills.iter().find(|s| s.name == "pdf").unwrap();
        assert_eq!(pdf.source, ".claude/skills");
        assert_eq!(skills.iter().find(|s| s.name == "deploy").unwrap().description, "Deploy things");

        let (p, s) = expand("/git:fix 42", &skills).unwrap();
        assert_eq!(p, "Fix issue 42");
        assert_eq!(s.kind, "command");
        let (p, _) = expand("  /pdf merge a and b", &skills).unwrap();
        assert!(p.contains("SKILL.md") && p.ends_with("merge a and b"));
        assert!(expand("/unknown x", &skills).is_none());
        assert!(expand("no slash", &skills).is_none());
        let _ = fs::remove_dir_all(root);
    }
}
