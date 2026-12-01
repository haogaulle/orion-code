use super::{git_bytes, has_head};
use crate::error::Result;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    /// Path relative to the repository root (forward slashes).
    pub path: String,
    /// Absolute, normalised path.
    pub abs: String,
    /// "added" | "modified" | "deleted" | "renamed" | "untracked" | "conflicted"
    pub status: String,
    pub staged: bool,
    pub additions: u32,
    pub deletions: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// Conflicted only: git's two-letter code ("UU" both modified, "UD" deleted by them, ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<String>,
    /// Conflicted only: the file still holds conflict markers.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub markers: bool,
}

fn classify(x: u8, y: u8) -> &'static str {
    match (x, y) {
        (b'?', b'?') => "untracked",
        (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => "conflicted",
        (b'R', _) | (_, b'R') => "renamed",
        (b'A', _) | (_, b'A') => "added",
        (b'D', _) | (_, b'D') => "deleted",
        _ => "modified",
    }
}

pub fn status(repo: &Path) -> Result<Vec<ChangedFile>> {
    let root = crate::proc::norm(repo);
    let raw = git_bytes(repo, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])?;
    let mut parts = raw.split(|b| *b == 0).filter(|p| !p.is_empty());
    let mut files = Vec::new();
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue;
        }
        let (x, y) = (entry[0], entry[1]);
        let path = String::from_utf8_lossy(&entry[3..]).into_owned();
        let old_path = if x == b'R' || x == b'C' {
            parts.next().map(|p| String::from_utf8_lossy(p).into_owned())
        } else {
            None
        };
        let status = classify(x, y);
        let conflict = (status == "conflicted").then(|| String::from_utf8_lossy(&[x, y]).into_owned());
        let markers = conflict.is_some() && super::op::has_markers(&repo.join(&path));
        files.push(ChangedFile {
            abs: format!("{root}/{path}"),
            path,
            status: status.into(),
            conflict,
            markers,
            staged: x != b' ' && x != b'?',
            additions: 0,
            deletions: 0,
            old_path,
        });
    }

    // Line stats for tracked changes (vs HEAD), counted for untracked text files.
    let mut stats: HashMap<String, (u32, u32)> = HashMap::new();
    if has_head(repo) {
        if let Ok(raw) = git_bytes(repo, &["diff", "HEAD", "--numstat", "--no-renames", "-z"]) {
            for rec in raw.split(|b| *b == 0).filter(|p| !p.is_empty()) {
                let s = String::from_utf8_lossy(rec);
                let mut it = s.splitn(3, '\t');
                let (a, d, p) = (it.next(), it.next(), it.next());
                if let (Some(a), Some(d), Some(p)) = (a, d, p) {
                    stats.insert(p.to_string(), (a.parse().unwrap_or(0), d.parse().unwrap_or(0)));
                }
            }
        }
    }
    for f in &mut files {
        if let Some((a, d)) = stats.get(&f.path) {
            f.additions = *a;
            f.deletions = *d;
        } else if f.status == "untracked" || f.status == "added" {
            let p = repo.join(&f.path);
            if let Ok(meta) = std::fs::metadata(&p) {
                if meta.len() < 2_000_000 {
                    if let Ok(bytes) = std::fs::read(&p) {
                        if !bytes.contains(&0) {
                            f.additions = bytes.iter().filter(|b| **b == b'\n').count() as u32
                                + u32::from(!bytes.is_empty() && !bytes.ends_with(b"\n"));
                        }
                    }
                }
            }
        }
    }
    Ok(files)
}
