//! Browsing and editing the files of a repository, worktree or workspace.
//!
//! Every path from the front end is relative to a root (the repository / worktree
//! folder) and must stay inside it. A workspace has no folder holding its members:
//! its tree is a set of mounts, each member's folder showing as a top-level folder
//! named after it, and `locate` turns such a path into a folder and a path in it.

use crate::agent::attach::{encode_b64, mime_of};
use crate::bail;
use crate::error::Result;
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Larger text files are not opened in the editor.
const MAX_TEXT: u64 = 8 * 1024 * 1024;
const MAX_IMAGE: u64 = 20 * 1024 * 1024;
/// Upper bound on the quick-open index.
const MAX_INDEX: usize = 60_000;
/// Directories never descended into when indexing folders that are not git repositories.
const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".venv", "venv", "__pycache__", "dist", "build", ".next", ".cache"];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// Matched by .gitignore (shown dimmed).
    pub ignored: bool,
    pub symlink: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileContent {
    /// "text" | "image" | "binary" | "large"
    pub kind: &'static str,
    pub text: Option<String>,
    /// `data:` URL for images.
    pub data_url: Option<String>,
    /// "utf-8" | "utf-8-bom" | "utf-16le" | "utf-16be" | "gb18030"
    pub encoding: &'static str,
    pub size: u64,
    /// Modification time in milliseconds; sent back on save to detect outside changes.
    pub mtime: u64,
}

/// `rel` joined onto `root`, refusing anything that could leave `root`.
fn resolve(root: &str, rel: &str) -> Result<PathBuf> {
    let root = PathBuf::from(root);
    if !root.is_dir() {
        bail!("目录不存在：{}", root.display());
    }
    let rel = rel.replace('\\', "/");
    let mut out = root.clone();
    for c in Path::new(rel.trim_matches('/')).components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            _ => bail!("无效的路径：{rel}"),
        }
    }
    Ok(out)
}

/// A workspace's members: (name, folder).
pub type Mounts = [(String, String)];

/// The member folder that `rel` (`<name>/<path>`) is in, the path inside it,
/// and the prefix (`<name>/`) that turns paths inside it back into tree paths.
pub fn locate(mounts: &Mounts, rel: &str) -> Result<(String, String, String)> {
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_matches('/');
    let (name, rest) = rel.split_once('/').unwrap_or((rel, ""));
    if name.is_empty() {
        bail!("请在工作区的某个仓库或工作树中操作");
    }
    let (_, dir) = mounts.iter().find(|(n, _)| n == name).ok_or_else(|| crate::error::AppError::Msg(format!("工作区中没有「{name}」，请在某个仓库或工作树中操作")))?;
    Ok((dir.clone(), rest.to_string(), format!("{name}/")))
}

/// The top level of a workspace's tree: one folder per member.
pub fn list_mounts(mounts: &Mounts) -> Vec<Entry> {
    mounts.iter().map(|(name, _)| Entry { name: name.clone(), dir: true, size: 0, ignored: false, symlink: false }).collect()
}

/// `index` over every member of a workspace, as tree paths.
pub fn index_mounts(mounts: &Mounts) -> Vec<String> {
    let mut out = Vec::new();
    for (name, dir) in mounts {
        let p = Path::new(dir);
        if p.is_dir() {
            collect(p, &format!("{name}/"), &mut out, 0);
        }
    }
    out.sort_by_cached_key(|s| s.to_lowercase());
    out
}

fn mtime_ms(meta: &fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn valid_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.chars().any(|c| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control())
        || name.ends_with(' ')
        || name.ends_with('.');
    if bad {
        bail!("文件名无效：{name}");
    }
    Ok(())
}

/// Which of `names` (entries of `dir`) git ignores. Empty outside a repository.
fn ignored(dir: &Path, names: &[(String, bool)]) -> Vec<bool> {
    let mut out = vec![false; names.len()];
    if names.is_empty() {
        return out;
    }
    let child = crate::proc::command("git")
        .current_dir(dir)
        .args(["check-ignore", "-z", "--stdin"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return out };
    if let Some(mut stdin) = child.stdin.take() {
        let mut buf = Vec::new();
        for (n, is_dir) in names {
            buf.extend_from_slice(n.as_bytes());
            if *is_dir {
                buf.push(b'/');
            }
            buf.push(0);
        }
        let _ = stdin.write_all(&buf);
    }
    // Exit status 1 just means "nothing ignored"; 128 means not a repository.
    let Ok(o) = child.wait_with_output() else { return out };
    let hits: std::collections::HashSet<&str> = o
        .stdout
        .split(|b| *b == 0)
        .filter_map(|s| std::str::from_utf8(s).ok())
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .collect();
    for (i, (n, _)) in names.iter().enumerate() {
        out[i] = hits.contains(n.as_str());
    }
    out
}

pub fn list_dir(root: &str, rel: &str) -> Result<Vec<Entry>> {
    let dir = resolve(root, rel)?;
    let mut raw = Vec::new();
    for e in fs::read_dir(&dir)? {
        let Ok(e) = e else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let symlink = e.file_type().map(|t| t.is_symlink()).unwrap_or(false);
        // Follow symlinks so linked folders can be expanded.
        let meta = fs::metadata(e.path()).ok();
        let dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size = meta.as_ref().map(|m| if m.is_dir() { 0 } else { m.len() }).unwrap_or(0);
        raw.push((name, dir, size, symlink));
    }
    let keys: Vec<(String, bool)> = raw.iter().map(|(n, d, ..)| (n.clone(), *d)).collect();
    let ign = ignored(&dir, &keys);
    let mut out: Vec<Entry> = raw
        .into_iter()
        .zip(ign)
        .map(|((name, dir, size, symlink), ignored)| Entry { name, dir, size, ignored, symlink })
        .collect();
    out.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

const IMAGE_EXT: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "avif"];

fn is_image(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).map(|e| IMAGE_EXT.contains(&e.to_ascii_lowercase().as_str())).unwrap_or(false)
}

/// Decode file bytes, returning the text and the encoding to save it back with.
/// None for binary data.
fn decode(bytes: &[u8]) -> Option<(String, &'static str)> {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8(rest.to_vec()).ok().map(|s| (s, "utf-8-bom"));
    }
    if bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF") {
        let le = bytes[0] == 0xFF;
        let body = &bytes[2..];
        if body.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = body.chunks(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        return String::from_utf16(&units).ok().map(|s| (s, if le { "utf-16le" } else { "utf-16be" }));
    }
    if bytes[..bytes.len().min(8000)].contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some((s.to_string(), "utf-8")),
        Err(_) => {
            // Files written by older Chinese Windows tools are commonly GBK.
            let (s, had_errors) = encoding_rs::GB18030.decode_without_bom_handling(bytes);
            if had_errors {
                None
            } else {
                Some((s.into_owned(), "gb18030"))
            }
        }
    }
}

fn encode(text: &str, encoding: &str) -> Result<Vec<u8>> {
    Ok(match encoding {
        "utf-8-bom" => [b"\xEF\xBB\xBF".as_slice(), text.as_bytes()].concat(),
        "utf-16le" => [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(|u| u.to_le_bytes())).collect(),
        "utf-16be" => [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(|u| u.to_be_bytes())).collect(),
        "gb18030" => {
            let (b, _, unmappable) = encoding_rs::GB18030.encode(text);
            if unmappable {
                bail!("内容含有 GB18030 无法表示的字符");
            }
            b.into_owned()
        }
        _ => text.as_bytes().to_vec(),
    })
}

pub fn read(root: &str, rel: &str) -> Result<FileContent> {
    let path = resolve(root, rel)?;
    let meta = fs::metadata(&path)?;
    if meta.is_dir() {
        bail!("{rel} 是文件夹");
    }
    let size = meta.len();
    let mtime = mtime_ms(&meta);
    let base = FileContent { kind: "binary", text: None, data_url: None, encoding: "utf-8", size, mtime };
    if is_image(&path) {
        if size > MAX_IMAGE {
            return Ok(FileContent { kind: "large", ..base });
        }
        let data = fs::read(&path)?;
        let mime = mime_of(&path.to_string_lossy());
        return Ok(FileContent { kind: "image", data_url: Some(format!("data:{mime};base64,{}", encode_b64(&data))), ..base });
    }
    if size > MAX_TEXT {
        return Ok(FileContent { kind: "large", ..base });
    }
    let bytes = fs::read(&path)?;
    Ok(match decode(&bytes) {
        Some((text, encoding)) => FileContent { kind: "text", text: Some(text), encoding, ..base },
        None => base,
    })
}

/// Save `text`; refuses when the file changed on disk since `expected_mtime` unless `force`.
/// Returns the new modification time.
pub fn write(root: &str, rel: &str, text: &str, encoding: &str, expected_mtime: Option<u64>, force: bool) -> Result<u64> {
    let path = resolve(root, rel)?;
    if let (Some(exp), false) = (expected_mtime, force) {
        match fs::metadata(&path) {
            Ok(m) if mtime_ms(&m) != exp => bail!("CONFLICT: 文件已在磁盘上被修改"),
            Err(_) => bail!("CONFLICT: 文件已在磁盘上被删除"),
            _ => {}
        }
    }
    let bytes = encode(text, encoding)?;
    // Write in place (not via rename) so links, permissions and watchers keep working.
    fs::write(&path, bytes)?;
    Ok(fs::metadata(&path).map(|m| mtime_ms(&m)).unwrap_or(0))
}

/// Modification times of `rels` (None when missing), to notice changes made outside the editor.
pub fn stat(root: &str, rels: &[String]) -> Vec<Option<u64>> {
    rels.iter().map(|r| resolve(root, r).ok().and_then(|p| fs::metadata(p).ok()).filter(|m| m.is_file()).map(|m| mtime_ms(&m))).collect()
}

/// Create an empty file or a folder at `rel` (parents included). Returns the normalised relative path.
pub fn create(root: &str, rel: &str, dir: bool) -> Result<String> {
    let path = resolve(root, rel)?;
    if let Some(name) = path.file_name() {
        valid_name(&name.to_string_lossy())?;
    }
    if path.exists() {
        bail!("{rel} 已存在");
    }
    if dir {
        fs::create_dir_all(&path)?;
    } else {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
    }
    Ok(rel_of(root, &path))
}

pub fn rename(root: &str, from: &str, to: &str) -> Result<String> {
    let src = resolve(root, from)?;
    let dst = resolve(root, to)?;
    if let Some(name) = dst.file_name() {
        valid_name(&name.to_string_lossy())?;
    }
    if src == Path::new(root) {
        bail!("不能重命名根目录");
    }
    // Renaming only the letter case of a name is fine on case-insensitive file systems.
    let case_only = src.to_string_lossy().to_lowercase() == dst.to_string_lossy().to_lowercase();
    if dst.exists() && !case_only {
        bail!("{to} 已存在");
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(&src, &dst)?;
    Ok(rel_of(root, &dst))
}

pub fn delete(root: &str, rel: &str) -> Result<()> {
    let path = resolve(root, rel)?;
    if path == Path::new(root) || rel.trim_matches(['/', '\\', '.']).is_empty() {
        bail!("不能删除根目录");
    }
    let meta = fs::symlink_metadata(&path)?;
    if meta.is_dir() {
        if path.join(".git").exists() {
            bail!("{rel} 是一个 Git 仓库或工作树，请在工作区或工作树管理中移除");
        }
        fs::remove_dir_all(&path)?;
    } else {
        fs::remove_file(&path)?;
    }
    Ok(())
}

fn rel_of(root: &str, p: &Path) -> String {
    p.strip_prefix(root).map(crate::proc::norm).unwrap_or_else(|_| crate::proc::norm(p)).trim_start_matches('/').to_string()
}

/// Every file under `root` for quick open: tracked and untracked-but-not-ignored files of each
/// git repository/worktree, plus plain files in folders outside repositories.
pub fn index(root: &str) -> Result<Vec<String>> {
    let root_path = resolve(root, "")?;
    let mut out = Vec::new();
    collect(&root_path, "", &mut out, 0);
    out.sort_by_cached_key(|s| s.to_lowercase());
    Ok(out)
}

fn collect(dir: &Path, prefix: &str, out: &mut Vec<String>, depth: usize) {
    if out.len() >= MAX_INDEX {
        return;
    }
    let use_git = dir.join(".git").exists()
        || (depth == 0 && crate::git::git_ok(dir, &["rev-parse", "--is-inside-work-tree"]));
    if use_git {
        if let Ok(raw) = crate::git::git_bytes(dir, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"]) {
            let mut seen = std::collections::HashSet::new();
            for f in raw.split(|b| *b == 0).filter(|s| !s.is_empty()) {
                let f = String::from_utf8_lossy(f);
                // `--cached` lists deleted files and repeats conflicted ones.
                if !seen.insert(f.to_string()) || !dir.join(f.as_ref()).is_file() {
                    continue;
                }
                out.push(format!("{prefix}{f}"));
                if out.len() >= MAX_INDEX {
                    return;
                }
            }
            return;
        }
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut subdirs = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if depth < 8 && !SKIP_DIRS.contains(&name.as_str()) {
                subdirs.push(name);
            }
        } else if ft.is_file() || ft.is_symlink() {
            out.push(format!("{prefix}{name}"));
        }
    }
    for name in subdirs {
        collect(&dir.join(&name), &format!("{prefix}{name}/"), out, depth + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("orion-files-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn rejects_escaping_paths() {
        let d = tmp();
        let r = d.to_string_lossy().to_string();
        assert!(resolve(&r, "../x").is_err());
        assert!(resolve(&r, "a/../../x").is_err());
        assert!(resolve(&r, "a/./b").is_ok());
        #[cfg(windows)]
        assert!(resolve(&r, "C:/Windows").is_err());
        #[cfg(not(windows))]
        assert!(resolve(&r, "/etc/passwd").map(|p| p.starts_with(&d)).unwrap_or(true));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn workspace_mounts() {
        let (a, b) = (tmp(), tmp());
        fs::write(a.join("x.txt"), "x").unwrap();
        fs::create_dir_all(b.join("src")).unwrap();
        fs::write(b.join("src/y.txt"), "y").unwrap();
        let m = vec![("one".to_string(), a.to_string_lossy().into_owned()), ("two".to_string(), b.to_string_lossy().into_owned())];
        let names: Vec<_> = list_mounts(&m).into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["one", "two"]);
        let (root, rel, prefix) = locate(&m, "two/src/y.txt").unwrap();
        assert_eq!((root.as_str(), rel.as_str(), prefix.as_str()), (m[1].1.as_str(), "src/y.txt", "two/"));
        assert_eq!(read(&root, &rel).unwrap().text.as_deref(), Some("y"));
        assert_eq!(locate(&m, "one").unwrap().1, "");
        assert!(locate(&m, "").is_err() && locate(&m, "three/a").is_err() && locate(&m, "new.txt").is_err());
        assert_eq!(index_mounts(&m), vec!["one/x.txt".to_string(), "two/src/y.txt".to_string()]);
        // a member's own folder can't be removed through the tree
        let (root, rel, _) = locate(&m, "one").unwrap();
        assert!(delete(&root, &rel).is_err() && rename(&root, &rel, "z").is_err());
        fs::remove_dir_all(a).unwrap();
        fs::remove_dir_all(b).unwrap();
    }

    #[test]
    fn encodings_roundtrip() {
        for enc in ["utf-8", "utf-8-bom", "utf-16le", "utf-16be", "gb18030"] {
            let text = "中文 hello\r\nline2";
            let bytes = encode(text, enc).unwrap();
            let (back, got) = decode(&bytes).unwrap();
            assert_eq!(back, text, "{enc}");
            // Plain ASCII-free GB18030 bytes are detected as such; UTF-8 stays UTF-8.
            assert_eq!(got, enc, "{enc}");
        }
        assert!(decode(b"\x00\x01\x02binary").is_none());
    }

    #[test]
    fn write_detects_conflicts() {
        let d = tmp();
        let r = d.to_string_lossy().to_string();
        assert_eq!(create(&r, "sub/a.txt", false).unwrap(), "sub/a.txt");
        let f = read(&r, "sub/a.txt").unwrap();
        assert_eq!(f.kind, "text");
        let m = write(&r, "sub/a.txt", "one", "utf-8", Some(f.mtime), false).unwrap();
        assert!(write(&r, "sub/a.txt", "two", "utf-8", Some(m + 5000), false).unwrap_err().to_string().starts_with("CONFLICT"));
        write(&r, "sub/a.txt", "two", "utf-8", Some(m + 5000), true).unwrap();
        assert_eq!(read(&r, "sub/a.txt").unwrap().text.unwrap(), "two");
        assert_eq!(rename(&r, "sub/a.txt", "sub/b.txt").unwrap(), "sub/b.txt");
        assert_eq!(stat(&r, &["sub/b.txt".into(), "sub/a.txt".into()])[1], None);
        let names: Vec<_> = list_dir(&r, "").unwrap().into_iter().map(|e| (e.name, e.dir)).collect();
        assert_eq!(names, vec![("sub".to_string(), true)]);
        assert_eq!(index(&r).unwrap(), vec!["sub/b.txt".to_string()]);
        assert!(delete(&r, "").is_err());
        delete(&r, "sub").unwrap();
        assert!(list_dir(&r, "").unwrap().is_empty());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn index_respects_gitignore_in_git_subdir() {
        let d = tmp();
        crate::git::git(&d, &["init", "-q", "-b", "main"]).unwrap();
        fs::write(d.join(".gitignore"), "*.ignored\n").unwrap();
        fs::create_dir_all(d.join("services/pay/src")).unwrap();
        fs::write(d.join("services/pay/src/lib.rs"), "pub fn ok() {}\n").unwrap();
        fs::write(d.join("services/pay/secret.ignored"), "nope").unwrap();
        fs::write(d.join("other.txt"), "outside").unwrap();
        let sub = d.join("services/pay");
        let got = index(&sub.to_string_lossy()).unwrap();
        assert_eq!(got, vec!["src/lib.rs".to_string()]);
        fs::remove_dir_all(d).unwrap();
    }
}
