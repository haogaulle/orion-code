//! Files attached to a chat message: pasted/dropped data is saved under the
//! app's data folder, picked files are referenced where they are. The agent
//! gets their absolute paths (and Codex / Antigravity receive images natively).

use crate::bail;
use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub size: u64,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }
}

const MAX_SAVE: usize = 50 * 1024 * 1024;
const MAX_PREVIEW: u64 = 20 * 1024 * 1024;

pub fn mime_of(name: &str) -> &'static str {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "zip" => "application/zip",
        "md" | "markdown" => "text/markdown",
        "txt" | "log" | "csv" | "tsv" | "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "java" | "c" | "h" | "cpp" | "hpp" | "toml" | "yaml" | "yml" | "xml" | "html" | "css" | "sh" | "sql" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn ext_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        "application/pdf" => "pdf",
        _ => "bin",
    }
}

/// A file name safe on every platform, keeping the extension.
fn safe_name(name: &str, mime: &str) -> String {
    let base = Path::new(name).file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let mut s: String = base
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | ',') { '_' } else { c })
        .collect();
    s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        s = "pasted".into();
    }
    if Path::new(&s).extension().is_none() {
        s.push('.');
        s.push_str(ext_for_mime(mime));
    }
    if s.chars().count() > 80 {
        let ext = Path::new(&s).extension().and_then(|e| e.to_str()).unwrap_or("bin").to_string();
        let stem: String = s.chars().take(60).collect();
        s = format!("{stem}.{ext}");
    }
    s
}

/// Save pasted/dropped bytes (base64) into `dir`.
pub fn save(dir: &Path, name: &str, mime: &str, data_b64: &str) -> Result<Attachment> {
    let data = decode_b64(data_b64).ok_or("附件数据无效")?;
    if data.len() > MAX_SAVE {
        bail!("附件过大（超过 {} MB）", MAX_SAVE / 1024 / 1024);
    }
    std::fs::create_dir_all(dir)?;
    let mime = if mime.is_empty() { mime_of(name) } else { mime };
    let file = dir.join(format!("{}-{}", crate::store::new_id(), safe_name(name, mime)));
    std::fs::write(&file, &data)?;
    let name = if name.trim().is_empty() { file.file_name().unwrap().to_string_lossy().into_owned() } else { name.trim().to_string() };
    Ok(Attachment { path: crate::proc::norm(&file), name, mime: mime.to_string(), size: data.len() as u64 })
}

/// Describe files picked from disk (referenced in place).
pub fn info(paths: &[String]) -> Result<Vec<Attachment>> {
    let mut out = Vec::new();
    for p in paths {
        let path = PathBuf::from(p);
        let meta = std::fs::metadata(&path).map_err(|e| format!("无法读取 {p}: {e}"))?;
        if !meta.is_file() {
            bail!("不是文件: {p}");
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
        out.push(Attachment { path: crate::proc::norm(&path), mime: mime_of(&name).into(), name, size: meta.len() });
    }
    Ok(out)
}

/// `data:` URL of an image attachment for thumbnails.
pub fn preview(path: &str) -> Result<String> {
    let meta = std::fs::metadata(path)?;
    let mime = mime_of(path);
    if !mime.starts_with("image/") || meta.len() > MAX_PREVIEW {
        bail!("无法预览");
    }
    let data = std::fs::read(path)?;
    Ok(format!("data:{mime};base64,{}", encode_b64(&data)))
}

/// The block appended to the prompt that tells the agent about the files.
pub fn prompt_block(atts: &[Attachment], agent: &str) -> String {
    if atts.is_empty() {
        return String::new();
    }
    let mut s = String::from("<attachments>\nThe user attached the following files (absolute paths). Open them as needed");
    if atts.iter().any(Attachment::is_image) {
        s.push_str(if agent == "claude" { "; view images with the Read tool" } else { "; images are also attached to this message" });
    }
    s.push_str(":\n");
    for a in atts {
        s.push_str(&format!("- {} ({}{})\n", a.path, if a.mime.is_empty() { "file" } else { &a.mime }, if a.size > 0 { format!(", {}", human_size(a.size)) } else { String::new() }));
    }
    s.push_str("</attachments>");
    s
}

fn human_size(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MB", n as f64 / 1048576.0)
    } else if n >= 1024 {
        format!("{:.0} KB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode_b64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Accepts plain base64 or a `data:...;base64,` URL; ignores whitespace.
pub fn decode_b64(s: &str) -> Option<Vec<u8>> {
    let s = match s.find(";base64,") {
        Some(i) if s.starts_with("data:") => &s[i + 8..],
        _ => s,
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = buf << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0, 255, 128, 7]] {
            let e = encode_b64(data);
            assert_eq!(decode_b64(&e).unwrap(), data);
        }
        assert_eq!(encode_b64(b"foobar"), "Zm9vYmFy");
        assert_eq!(decode_b64("data:image/png;base64,Zm9v").unwrap(), b"foo");
        assert!(decode_b64("Zm9v!").is_none());
    }

    #[test]
    fn names_and_saving() {
        assert_eq!(safe_name("a/b:c.png", "image/png"), "b_c.png");
        assert_eq!(safe_name("", "image/png"), "pasted.png");
        assert_eq!(safe_name("x,y", "image/jpeg"), "x_y.jpg");
        let dir = std::env::temp_dir().join(format!("orion-att-{}", crate::store::new_id()));
        let a = save(&dir, "shot.png", "", "Zm9v").unwrap();
        assert_eq!(a.mime, "image/png");
        assert_eq!(a.size, 3);
        assert_eq!(std::fs::read(&a.path).unwrap(), b"foo");
        let i = info(&[a.path.clone()]).unwrap();
        assert_eq!(i[0].size, 3);
        assert!(prompt_block(&i, "claude").contains(&a.path));
        let _ = std::fs::remove_dir_all(dir);
    }
}
