//! Gather evidence from OC's recorded file set, never from reviewer-supplied paths.
use super::*;
use crate::git;
use sha2::{Digest, Sha256};
use std::fs;

pub(super) fn check_command(v: &Value) -> bool {
    if !matches!(v["name"].as_str(), Some("Shell" | "Bash")) {
        return false;
    }
    let command = v["title"].as_str().unwrap_or("").to_lowercase();
    let mut words = command.split_whitespace();
    let first = words.next().unwrap_or("");
    if matches!(
        first,
        "echo" | "printf" | "cat" | "ls" | "pwd" | "true" | "false"
    ) {
        return false;
    }
    let parts: Vec<_> = command.split_whitespace().collect();
    if parts.windows(3).any(|w| w == ["git", "diff", "--check"]) {
        return true;
    }
    parts.iter().any(|w| {
        matches!(
            w.trim_matches(['"', '\'']),
            "test"
                | "check"
                | "lint"
                | "build"
                | "verify"
                | "pytest"
                | "vitest"
                | "jest"
                | "tsc"
                | "unittest"
                | "clippy"
                | "typecheck"
                | "gradlew"
                | "playwright"
                | "--check"
                | "go.test"
        ) || w.starts_with("test:")
            || w.ends_with("/pytest")
            || w.ends_with("/tsc")
    })
}

fn sensitive(path: &str) -> bool {
    let p = path.to_lowercase();
    p.split('/').any(|s| {
        matches!(
            s,
            ".git" | ".ssh" | ".npmrc" | ".netrc" | "credentials" | "id_rsa" | "id_ed25519"
        ) || s.starts_with(".env")
            || s.ends_with(".pem")
            || s.ends_with(".key")
            || s.ends_with(".p12")
    })
}
pub(super) fn redact(text: &str) -> String {
    text.lines()
        .map(|s| {
            let lower = s.to_lowercase();
            if [
                "password",
                "authorization:",
                "api_key",
                "apikey",
                "secret",
                "bearer ",
                "token=",
                "sk-",
                "private key",
                "密码",
                "密钥",
            ]
            .iter()
            .any(|key| lower.contains(key))
            {
                "[已隐藏敏感行]"
            } else {
                s
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn inspect(store: &Store, meta: &SessionMeta) -> Result<(String, String)> {
    if meta.access != "edit" {
        return Ok(Default::default());
    }
    let targets = agent::session_targets(store, meta);
    let mut hash = Sha256::new();
    let mut sample = String::new();
    if meta.files.len() > 80 {
        bail!("改动文件过多，请人工核对")
    }
    for f in &meta.files {
        let p = Path::new(&f.path);
        if !p.is_absolute()
            || p.components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            bail!("无法核对变更路径")
        }
        let t = targets
            .iter()
            .find(|t| p.starts_with(&t.work_path))
            .ok_or("文件超出工作范围")?;
        let root = Path::new(&t.git_path);
        let rel = p
            .strip_prefix(root)
            .map_err(|_| "仓库范围不符")?
            .to_string_lossy()
            .replace('\\', "/");
        if sensitive(&rel) {
            bail!("敏感文件请人工核对")
        }
        let parent = p.parent().ok_or("缺少父目录")?;
        if !parent
            .canonicalize()?
            .starts_with(fs::canonicalize(&t.work_path)?)
        {
            bail!("文件目录已变化")
        }
        let content = match fs::symlink_metadata(p) {
            Ok(m) if m.is_file() && m.len() <= 2_000_000 => fs::read(p)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            _ => bail!("大文件、链接或特殊文件请人工核对"),
        };
        hash.update(f.path.as_bytes());
        hash.update([p.exists() as u8]);
        hash.update(Sha256::digest(&content));
        let diff = if git::has_head(root) {
            hash.update(git::git(root, &["rev-parse", "HEAD"])?);
            if !git::git_ok(
                root,
                &[
                    "--literal-pathspecs",
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--check",
                    "HEAD",
                    "--",
                    &rel,
                ],
            ) {
                bail!("Git 差异检查未通过，请核对冲突标记或空白错误")
            }
            git::git(
                root,
                &[
                    "--literal-pathspecs",
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "HEAD",
                    "--",
                    &rel,
                ],
            )?
        } else {
            String::new()
        };
        hash.update(Sha256::digest(diff.as_bytes()));
        let excerpt = if diff.is_empty()
            && !git::git_ok(
                root,
                &[
                    "--literal-pathspecs",
                    "ls-files",
                    "--error-unmatch",
                    "--",
                    &rel,
                ],
            ) {
            std::str::from_utf8(&content).map_err(|_| "二进制文件请人工核对")?
        } else {
            &diff
        };
        if excerpt.contains("Binary files ") {
            bail!("二进制文件请人工核对")
        }
        if !excerpt.is_empty() {
            let left = 24000usize.saturating_sub(sample.chars().count());
            if left < excerpt.chars().count() {
                bail!("差异超过验收上下文，请分批或人工核对")
            }
            sample.push_str(&format!("\n{rel}\n{}", redact(excerpt)));
        }
    }
    Ok((format!("{:x}", hash.finalize()), sample))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unrelated_commands() {
        for command in ["git status", "echo test", "pwd", "ls"] {
            assert!(!check_command(&json!({"name":"Shell","title":command})));
        }
        assert!(check_command(
            &json!({"name":"Shell","title":"npm run test:unit"})
        ));
        assert!(sensitive("sub/.env.local"));
        assert!(!redact("ok\nTOKEN=topsecret").contains("topsecret"));
    }
}

#[cfg(test)]
mod repository_checks {
    use super::*;
    use crate::store::{Repo, TouchedFile};
    #[test]
    fn reads_live_diff_and_rejects_stale_or_sensitive_evidence() -> Result<()> {
        let root = std::env::temp_dir().join(new());
        let store = Store::load(root.clone())?;
        let repo = root.join("repo");
        fs::create_dir(&repo)?;
        git::git(&repo, &["init", "-q"])?;
        let path = repo.join("main.rs");
        fs::write(&path, "old\n")?;
        git::git(&repo, &["add", "main.rs"])?;
        git::git(
            &repo,
            &[
                "-c",
                "user.name=Nova",
                "-c",
                "user.email=nova@example.org",
                "commit",
                "-qm",
                "initial",
            ],
        )?;
        store.write(|d| {
            d.repos.push(Repo {
                id: "r".into(),
                name: "repo".into(),
                path: repo.to_string_lossy().to_string(),
                origin_url: None,
                added_at: 0,
                run_configs: vec![],
            });
            Ok(())
        })?;
        let mut m = agent::create(
            &store,
            agent::CreateSession {
                scope: Scope::Repo("r".into()),
                agent: "codex".into(),
                model: None,
                title: None,
                effort: None,
                fast: None,
                access: Some("edit".into()),
            },
        )?;
        m.files.push(TouchedFile {
            path: path.to_string_lossy().into(),
            kind: "write".into(),
            updated_at: 0,
        });
        fs::write(&path, "new\n")?;
        let (before, diff) = inspect(&store, &m)?;
        assert!(diff.contains("+new") && diff.contains("-old"));
        fs::write(&path, "updated\n")?;
        assert_ne!(before, inspect(&store, &m)?.0);
        fs::write(&path, "updated  \n")?;
        assert!(inspect(&store, &m).is_err());
        m.files[0].path = repo.join(".env").to_string_lossy().into();
        assert!(inspect(&store, &m).is_err());
        m.files[0].path = root.join("state.json").to_string_lossy().into();
        assert!(inspect(&store, &m).is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
