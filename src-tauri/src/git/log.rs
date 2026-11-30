use super::{git, graph};
use crate::error::Result;
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RefLabel {
    pub name: String,
    /// "head" | "local" | "remote" | "tag"
    pub kind: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub refs: Vec<RefLabel>,
    pub subject: String,
    pub graph: graph::GraphRow,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LogResult {
    pub commits: Vec<Commit>,
    pub lanes: usize,
    pub has_more: bool,
    pub head: Option<String>,
}

fn parse_refs(d: &str) -> Vec<RefLabel> {
    let mut out = Vec::new();
    for part in d.split(", ").filter(|s| !s.is_empty()) {
        let (part, is_head) = match part.strip_prefix("HEAD -> ") {
            Some(rest) => {
                out.push(RefLabel { name: "HEAD".into(), kind: "head".into() });
                (rest, true)
            }
            None => (part, false),
        };
        let _ = is_head;
        let label = if let Some(t) = part.strip_prefix("tag: refs/tags/") {
            RefLabel { name: t.into(), kind: "tag".into() }
        } else if let Some(b) = part.strip_prefix("refs/heads/") {
            RefLabel { name: b.into(), kind: "local".into() }
        } else if let Some(r) = part.strip_prefix("refs/remotes/") {
            if r.ends_with("/HEAD") {
                continue;
            }
            RefLabel { name: r.into(), kind: "remote".into() }
        } else if part == "HEAD" {
            RefLabel { name: "HEAD".into(), kind: "head".into() }
        } else {
            continue;
        };
        out.push(label);
    }
    out
}

/// Commit history with graph layout. `rev` = None means all refs.
pub fn log(repo: &Path, rev: Option<&str>, limit: usize, search: Option<&str>) -> Result<LogResult> {
    let fmt = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1e";
    let n = format!("-n{}", limit + 1);
    let mut args: Vec<String> = vec!["log".into(), fmt.into(), "--topo-order".into(), "--decorate=full".into(), n];
    if let Some(q) = search.map(str::trim).filter(|q| !q.is_empty()) {
        args.push(format!("--grep={q}"));
        args.push("--regexp-ignore-case".into());
    }
    match rev {
        Some(r) => args.push(r.into()),
        None => {
            args.push("--exclude=refs/stash".into());
            args.push("--all".into());
        }
    }
    let mut has_more = false;
    let raw = if super::has_head(repo) || rev.is_none() {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        git(repo, &a).unwrap_or_default()
    } else {
        String::new()
    };
    let mut entries: Vec<(String, Vec<String>, String, String, i64, String, String)> = Vec::new();
    for rec in raw.split('\u{1e}') {
        let rec = rec.trim_start_matches('\n');
        if rec.is_empty() {
            continue;
        }
        if entries.len() == limit {
            has_more = true;
            break;
        }
        let f: Vec<&str> = rec.splitn(7, '\u{1f}').collect();
        if f.len() < 7 {
            continue;
        }
        entries.push((
            f[0].into(),
            f[1].split_whitespace().map(String::from).collect(),
            f[2].into(),
            f[3].into(),
            f[4].parse().unwrap_or(0),
            f[5].into(),
            f[6].trim_end().into(),
        ));
    }
    // With a search filter the parent chain is broken; layout is still valid but sparse.
    let (rows, lanes) = graph::layout(entries.iter().map(|e| (e.0.as_str(), e.1.as_slice())));
    let commits = entries
        .into_iter()
        .zip(rows)
        .map(|((hash, parents, author, email, time, refs, subject), graph)| Commit {
            short: hash[..hash.len().min(8)].to_string(),
            hash,
            parents,
            author,
            email,
            time,
            refs: parse_refs(&refs),
            subject,
            graph,
        })
        .collect();
    let head = git(repo, &["rev-parse", "HEAD"]).ok().map(|s| s.trim().to_string());
    Ok(LogResult { commits, lanes, has_more, head })
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommitFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CommitDetail {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub author_time: i64,
    pub committer: String,
    pub commit_time: i64,
    pub message: String,
    pub files: Vec<CommitFile>,
}

pub fn detail(repo: &Path, hash: &str) -> Result<CommitDetail> {
    let raw = git(repo, &["show", "-s", "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ct%x1f%B", hash])?;
    let f: Vec<&str> = raw.splitn(8, '\u{1f}').collect();
    if f.len() < 8 {
        crate::bail!("无法解析提交 {hash}");
    }
    let parents: Vec<String> = f[1].split_whitespace().map(String::from).collect();
    let base: Vec<&str> = match parents.first() {
        Some(p) => vec!["diff", "-M", p.as_str(), hash],
        None => vec!["diff-tree", "-r", "--root", "-M", "--no-commit-id", hash],
    };
    let mut ns = base.clone();
    ns.insert(1, "--name-status");
    ns.insert(2, "-z");
    let mut nm = base;
    nm.insert(1, "--numstat");
    nm.insert(2, "-z");

    let mut files: Vec<CommitFile> = Vec::new();
    let name_status = super::git_bytes(repo, &ns)?;
    let mut it = name_status.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned());
    while let Some(code) = it.next() {
        let c = code.chars().next().unwrap_or('M');
        let (old_path, path) = if c == 'R' || c == 'C' {
            let old = it.next().unwrap_or_default();
            (Some(old), it.next().unwrap_or_default())
        } else {
            (None, it.next().unwrap_or_default())
        };
        let status = match c {
            'A' => "added",
            'D' => "deleted",
            'R' => "renamed",
            'C' => "copied",
            _ => "modified",
        };
        files.push(CommitFile { path, old_path, status: status.into(), additions: None, deletions: None });
    }
    // numstat -z: "add\tdel\tpath\0" or for renames "add\tdel\t\0old\0new\0"
    let numstat = super::git_bytes(repo, &nm)?;
    let mut parts = numstat.split(|b| *b == 0).map(|p| String::from_utf8_lossy(p).into_owned());
    while let Some(head) = parts.next() {
        if head.is_empty() {
            continue;
        }
        let mut cols = head.splitn(3, '\t');
        let a = cols.next().and_then(|x| x.parse().ok());
        let d = cols.next().and_then(|x| x.parse().ok());
        let mut path = cols.next().unwrap_or_default().to_string();
        if path.is_empty() {
            let _old = parts.next();
            path = parts.next().unwrap_or_default();
        }
        if let Some(file) = files.iter_mut().find(|x| x.path == path) {
            file.additions = a;
            file.deletions = d;
        }
    }
    Ok(CommitDetail {
        hash: f[0].into(),
        parents,
        author: f[2].into(),
        email: f[3].into(),
        author_time: f[4].parse().unwrap_or(0),
        committer: f[5].into(),
        commit_time: f[6].parse().unwrap_or(0),
        message: f[7].trim_end().into(),
        files,
    })
}
