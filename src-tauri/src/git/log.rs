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

fn parse_refs(d: &str, include_remotes: bool) -> Vec<RefLabel> {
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
            if !include_remotes || r.ends_with("/HEAD") {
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

/// Filter a list of revisions down to those that actually resolve in `repo`.
fn filter_existing_revs<'a>(repo: &Path, revs: &[&'a str]) -> Vec<&'a str> {
    let all_refs = git(repo, &["for-each-ref", "--format=%(refname)"]).unwrap_or_default();
    let existing: std::collections::HashSet<&str> = all_refs.lines().collect();
    let has_head = super::has_head(repo);
    revs.iter()
        .copied()
        .filter(|r| {
            if *r == "HEAD" {
                has_head
            } else if existing.contains(*r) {
                true
            } else if !r.starts_with("refs/") {
                super::git_ok(repo, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")])
            } else {
                false
            }
        })
        .collect()
}

/// Commit history with graph layout.
/// - `revs = None`: all branches (excluding `refs/remotes/*` unless `include_remotes` is true).
/// - `revs = Some(list)`: only commits reachable from `list` (e.g. `["HEAD"]` or selected branch refs).
///   Remote refs in `list` and remote ref decorations are excluded when `include_remotes` is false.
pub fn log(repo: &Path, revs: Option<&[String]>, include_remotes: bool, limit: usize, search: Option<&str>) -> Result<LogResult> {
    let fmt = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1e";
    let n = format!("-n{}", limit + 1);
    let mut base_args: Vec<String> = vec!["log".into(), fmt.into(), "--topo-order".into(), "--decorate=full".into(), n];
    if let Some(q) = search.map(str::trim).filter(|q| !q.is_empty()) {
        base_args.push(format!("--grep={q}"));
        base_args.push("--regexp-ignore-case".into());
    }
    let head = git(repo, &["rev-parse", "HEAD"]).ok().map(|s| s.trim().to_string());
    let raw = match revs {
        None => {
            let mut args = base_args;
            args.push("--exclude=refs/stash".into());
            if !include_remotes {
                args.push("--exclude=refs/remotes/*".into());
            }
            args.push("--all".into());
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            git(repo, &a).unwrap_or_default()
        }
        Some(list) => {
            let mut selected: Vec<&str> = Vec::new();
            for r in list {
                let r = r.trim();
                if r.is_empty() {
                    continue;
                }
                if !include_remotes && r.starts_with("refs/remotes/") {
                    continue;
                }
                if !selected.contains(&r) {
                    selected.push(r);
                }
            }
            if selected.is_empty() || (selected.len() == 1 && selected[0] == "HEAD" && head.is_none()) {
                return Ok(LogResult { commits: Vec::new(), lanes: 1, has_more: false, head });
            }
            let run_revs = |refs: &[&str]| -> Result<String> {
                let mut a: Vec<&str> = base_args.iter().map(String::as_str).collect();
                a.extend_from_slice(refs);
                a.push("--");
                git(repo, &a)
            };
            match run_revs(&selected) {
                Ok(out) => out,
                Err(_) => {
                    let valid = filter_existing_revs(repo, &selected);
                    if valid.is_empty() {
                        String::new()
                    } else {
                        run_revs(&valid).unwrap_or_default()
                    }
                }
            }
        }
    };
    let mut has_more = false;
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
            refs: parse_refs(&refs, include_remotes),
            subject,
            graph,
        })
        .collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    struct TempRepo(std::path::PathBuf);
    impl TempRepo {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("orion-log-{tag}-{}", crate::store::new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            let r = Self(dir);
            r.git(&["init", "-q", "-b", "main"]);
            r.git(&["config", "user.email", "t@example.com"]);
            r.git(&["config", "user.name", "tester"]);
            r
        }
        fn git(&self, args: &[&str]) -> String {
            git(&self.0, args).unwrap()
        }
        fn commit(&self, file: &str, content: &str, msg: &str) -> String {
            std::fs::write(self.0.join(file), content).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", msg]);
            self.git(&["rev-parse", "HEAD"]).trim().to_string()
        }
    }
    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn subjects(res: &LogResult) -> Vec<&str> {
        res.commits.iter().map(|c| c.subject.as_str()).collect()
    }

    fn has_remote_ref(res: &LogResult) -> bool {
        res.commits.iter().any(|c| c.refs.iter().any(|r| r.kind == "remote"))
    }

    #[test]
    fn all_mode_hides_remotes_when_disabled_and_shows_when_enabled() {
        let r = TempRepo::new("remotes");
        let base = r.commit("a", "1", "base");
        r.git(&["update-ref", "refs/remotes/origin/main", &base]);

        r.git(&["checkout", "-q", "-b", "feat-local"]);
        r.commit("b", "2", "local-only");

        r.git(&["checkout", "-q", "main"]);
        r.git(&["checkout", "-q", "-b", "tmp-remote"]);
        let rem_sha = r.commit("c", "3", "remote-only");
        r.git(&["update-ref", "refs/remotes/origin/feat/remote", &rem_sha]);
        r.git(&["checkout", "-q", "main"]);
        r.git(&["branch", "-q", "-D", "tmp-remote"]);

        // Default: include_remotes = false -> remote-only commit and remote ref badges excluded.
        let res_no_rem = log(&r.0, None, false, 100, None).unwrap();
        let s_no_rem = subjects(&res_no_rem);
        assert!(s_no_rem.contains(&"base"));
        assert!(s_no_rem.contains(&"local-only"));
        assert!(!s_no_rem.contains(&"remote-only"));
        assert!(!has_remote_ref(&res_no_rem));

        // Enabled: include_remotes = true -> remote-only commit and remote ref badges included.
        let res_rem = log(&r.0, None, true, 100, None).unwrap();
        let s_rem = subjects(&res_rem);
        assert!(s_rem.contains(&"base"));
        assert!(s_rem.contains(&"local-only"));
        assert!(s_rem.contains(&"remote-only"));
        assert!(has_remote_ref(&res_rem));
    }

    #[test]
    fn selected_branches_mode_filters_commits_and_respects_remote_toggle() {
        let r = TempRepo::new("selected");
        let base = r.commit("a", "1", "base");
        r.git(&["update-ref", "refs/remotes/origin/main", &base]);

        r.git(&["checkout", "-q", "-b", "branch-a"]);
        r.commit("a", "2", "commit-a");

        r.git(&["checkout", "-q", "main"]);
        r.git(&["checkout", "-q", "-b", "branch-b"]);
        r.commit("b", "2", "commit-b");

        r.git(&["checkout", "-q", "main"]);
        r.git(&["checkout", "-q", "-b", "tmp-c"]);
        let rem_c = r.commit("c", "3", "commit-remote-c");
        r.git(&["update-ref", "refs/remotes/origin/branch-c", &rem_c]);
        r.git(&["checkout", "-q", "main"]);
        r.git(&["branch", "-q", "-D", "tmp-c"]);

        // Only branch-a selected
        let refs_a = vec!["refs/heads/branch-a".to_string()];
        let res_a = log(&r.0, Some(&refs_a), false, 100, None).unwrap();
        assert_eq!(subjects(&res_a), vec!["commit-a", "base"]);
        assert!(!has_remote_ref(&res_a));

        // branch-a + branch-b selected
        let refs_ab = vec!["refs/heads/branch-a".to_string(), "refs/heads/branch-b".to_string()];
        let res_ab = log(&r.0, Some(&refs_ab), false, 100, None).unwrap();
        let s_ab = subjects(&res_ab);
        assert_eq!(s_ab.len(), 3);
        assert!(s_ab.contains(&"commit-a"));
        assert!(s_ab.contains(&"commit-b"));
        assert!(s_ab.contains(&"base"));

        // branch-a + remote branch-c: hidden when include_remotes = false, shown when true
        let refs_ar = vec!["refs/heads/branch-a".to_string(), "refs/remotes/origin/branch-c".to_string()];
        let res_ar_off = log(&r.0, Some(&refs_ar), false, 100, None).unwrap();
        assert_eq!(subjects(&res_ar_off), vec!["commit-a", "base"]);
        assert!(!has_remote_ref(&res_ar_off));

        let res_ar_on = log(&r.0, Some(&refs_ar), true, 100, None).unwrap();
        let s_ar_on = subjects(&res_ar_on);
        assert_eq!(s_ar_on.len(), 3);
        assert!(s_ar_on.contains(&"commit-a"));
        assert!(s_ar_on.contains(&"commit-remote-c"));
        assert!(has_remote_ref(&res_ar_on));

        // Empty selection returns empty commit list cleanly
        let empty: Vec<String> = vec![];
        let res_empty = log(&r.0, Some(&empty), false, 100, None).unwrap();
        assert!(res_empty.commits.is_empty());

        // Stale/deleted ref in selection does not break remaining valid refs
        let refs_stale = vec!["refs/heads/branch-a".to_string(), "refs/heads/deleted".to_string()];
        let res_stale = log(&r.0, Some(&refs_stale), false, 100, None).unwrap();
        assert_eq!(subjects(&res_stale), vec!["commit-a", "base"]);

        // Current branch (HEAD = main) hides remote ref badges when include_remotes = false
        let head_ref = vec!["HEAD".to_string()];
        let res_head_off = log(&r.0, Some(&head_ref), false, 100, None).unwrap();
        assert_eq!(subjects(&res_head_off), vec!["base"]);
        assert!(!has_remote_ref(&res_head_off));
        let res_head_on = log(&r.0, Some(&head_ref), true, 100, None).unwrap();
        assert!(has_remote_ref(&res_head_on));
    }
}
