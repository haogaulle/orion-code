use super::{git, git_stdin, graph};
use crate::error::Result;
use serde::Serialize;
use std::collections::HashSet;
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
    /// True when commits older than the `since_days` cutoff still exist.
    pub has_older: bool,
    pub head: Option<String>,
}

fn parse_refs(d: &str, include_remotes: bool, allowed_refs: Option<&HashSet<String>>) -> Vec<RefLabel> {
    let mut out = Vec::new();
    for part in d.split(", ").filter(|s| !s.is_empty()) {
        let (part, is_head) = match part.strip_prefix("HEAD -> ") {
            Some(rest) => (rest, true),
            None => (part, false),
        };
        let label = if let Some(t) = part.strip_prefix("tag: refs/tags/") {
            RefLabel { name: t.into(), kind: "tag".into() }
        } else if let Some(b) = part.strip_prefix("refs/heads/") {
            if allowed_refs.is_some_and(|set| !set.contains(part)) {
                continue;
            }
            RefLabel { name: b.into(), kind: "local".into() }
        } else if let Some(r) = part.strip_prefix("refs/remotes/") {
            if !include_remotes || r.ends_with("/HEAD") {
                continue;
            }
            if allowed_refs.is_some_and(|set| !set.contains(part)) {
                continue;
            }
            RefLabel { name: r.into(), kind: "remote".into() }
        } else if part == "HEAD" {
            if allowed_refs.is_some_and(|set| !set.contains("HEAD")) {
                continue;
            }
            RefLabel { name: "HEAD".into(), kind: "head".into() }
        } else {
            continue;
        };
        if is_head {
            out.push(RefLabel { name: "HEAD".into(), kind: "head".into() });
        }
        out.push(label);
    }
    out
}

/// Filter a list of revisions down to those that actually resolve in `repo`.
fn filter_existing_revs<'a>(repo: &Path, revs: &[&'a str]) -> Vec<&'a str> {
    let all_refs = git(repo, &["for-each-ref", "--format=%(refname)"]).unwrap_or_default();
    let existing: HashSet<&str> = all_refs.lines().collect();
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

enum RevTarget {
    All { exclude_remotes: bool },
    Refs(Vec<String>),
}

fn run_git_log(repo: &Path, args: &[String], target: &RevTarget) -> String {
    match target {
        RevTarget::All { exclude_remotes } => {
            let mut a: Vec<&str> = Vec::with_capacity(args.len() + 4);
            a.push("log");
            a.extend(args.iter().map(String::as_str));
            a.push("--exclude=refs/stash");
            if *exclude_remotes {
                a.push("--exclude=refs/remotes/*");
            }
            a.push("--all");
            git(repo, &a).unwrap_or_default()
        }
        RevTarget::Refs(refs) => {
            let run_refs = |list: &[&str]| -> Result<String> {
                let mut a: Vec<&str> = Vec::with_capacity(args.len() + 3);
                a.push("log");
                a.extend(args.iter().map(String::as_str));
                a.push("--stdin");
                a.push("--");
                git_stdin(repo, &a, &list.join("\n"))
            };
            let ref_slices: Vec<&str> = refs.iter().map(String::as_str).collect();
            match run_refs(&ref_slices) {
                Ok(out) => out,
                Err(_) => {
                    let valid = filter_existing_revs(repo, &ref_slices);
                    if valid.is_empty() {
                        String::new()
                    } else {
                        run_refs(&valid).unwrap_or_default()
                    }
                }
            }
        }
    }
}

/// Return branch refs whose tip commit is within `days` days of `now` (unix seconds).
/// Includes detached `HEAD` if it is within the window.
fn active_branch_refs_at(repo: &Path, include_remotes: bool, days: u32, now: i64) -> Vec<String> {
    let cutoff = now.saturating_sub(i64::from(days) * 86_400);
    let mut args = vec![
        "for-each-ref",
        "--format=%(refname)%1f%(symref)%1f%(committerdate:unix)%1f%(authordate:unix)",
        "refs/heads",
    ];
    if include_remotes {
        args.push("refs/remotes");
    }
    let out = git(repo, &args).unwrap_or_default();
    let mut refs = Vec::new();
    for line in out.lines() {
        let mut f = line.split('\u{1f}');
        let Some(refname) = f.next() else { continue };
        let symref = f.next().unwrap_or("");
        if refname.is_empty() || !symref.is_empty() || refname.ends_with("/HEAD") {
            continue;
        }
        let committer_ts = f.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        let author_ts = f.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        if committer_ts.max(author_ts) >= cutoff {
            refs.push(refname.to_string());
        }
    }
    if super::current_branch(repo).is_none() && super::has_head(repo) {
        if let Ok(raw) = git(repo, &["show", "-s", "--format=%ct%x1f%at", "HEAD"]) {
            let mut f = raw.trim().split('\u{1f}');
            let ct = f.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            let at = f.next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            if ct.max(at) >= cutoff {
                refs.push("HEAD".into());
            }
        }
    }
    refs
}

/// Commit history with graph layout.
/// - `revs = None`: all branches (excluding `refs/remotes/*` unless `include_remotes` is true).
///   When `active_days = Some(days)` (with `days > 0`), only branches with commits within the last
///   `days` days are included (and only those branches' ref badges are shown).
/// - `revs = Some(list)`: only commits reachable from `list` (e.g. `["HEAD"]` or selected branch refs).
///   Remote refs in `list` and remote ref decorations are excluded when `include_remotes` is false.
/// - `since_days = Some(days)` (with `days > 0`): cut off commit traversal at `now - days * 86400`,
///   setting `has_older = true` when older commits still exist beyond the cutoff.
pub fn log(
    repo: &Path,
    revs: Option<&[String]>,
    include_remotes: bool,
    active_days: Option<u32>,
    since_days: Option<u32>,
    limit: usize,
    search: Option<&str>,
) -> Result<LogResult> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    log_at(repo, revs, include_remotes, active_days, since_days, limit, search, now)
}

#[allow(clippy::too_many_arguments)]
fn log_at(
    repo: &Path,
    revs: Option<&[String]>,
    include_remotes: bool,
    active_days: Option<u32>,
    since_days: Option<u32>,
    limit: usize,
    search: Option<&str>,
    now: i64,
) -> Result<LogResult> {
    let fmt = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1e";
    let n = format!("-n{}", limit + 1);
    let mut base_args: Vec<String> = vec![fmt.into(), "--topo-order".into(), "--decorate=full".into(), n];
    let search_q = search.map(str::trim).filter(|q| !q.is_empty());
    if let Some(q) = search_q {
        base_args.push(format!("--grep={q}"));
        base_args.push("--regexp-ignore-case".into());
    }
    let active_days = active_days.filter(|&d| d > 0);
    let since_cutoff = since_days.filter(|&d| d > 0).map(|d| now.saturating_sub(i64::from(d) * 86_400));
    if let Some(cutoff) = since_cutoff {
        base_args.push(format!("--since=@{cutoff}"));
    }
    let head = git(repo, &["rev-parse", "HEAD"]).ok().map(|s| s.trim().to_string());
    let mut allowed_refs: Option<HashSet<String>> = None;
    let target = match revs {
        None => match active_days {
            None => RevTarget::All { exclude_remotes: !include_remotes },
            Some(days) => {
                let refs = active_branch_refs_at(repo, include_remotes, days, now);
                if refs.is_empty() {
                    return Ok(LogResult { commits: Vec::new(), lanes: 1, has_more: false, has_older: false, head });
                }
                allowed_refs = Some(refs.iter().cloned().collect());
                RevTarget::Refs(refs)
            }
        },
        Some(list) => {
            let mut selected: Vec<String> = Vec::new();
            for r in list {
                let r = r.trim();
                if r.is_empty() {
                    continue;
                }
                if !include_remotes && r.starts_with("refs/remotes/") {
                    continue;
                }
                if !selected.iter().any(|x| x == r) {
                    selected.push(r.to_string());
                }
            }
            if selected.is_empty() || (selected.len() == 1 && selected[0] == "HEAD" && head.is_none()) {
                return Ok(LogResult { commits: Vec::new(), lanes: 1, has_more: false, has_older: false, head });
            }
            RevTarget::Refs(selected)
        }
    };
    let raw = run_git_log(repo, &base_args, &target);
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
    let entry_hashes: HashSet<&str> = entries.iter().map(|e| e.0.as_str()).collect();
    let has_older = match since_cutoff {
        None => false,
        Some(_) if has_more => false,
        Some(cutoff) => {
            // Fast path: if any loaded commit points to a parent outside the loaded window (no search),
            // older commits definitely exist without running another git process.
            let has_missing_parent =
                search_q.is_none() && entries.iter().any(|e| e.1.iter().any(|p| !entry_hashes.contains(p.as_str())));
            if has_missing_parent {
                true
            } else {
                let mut probe_args: Vec<String> = vec!["--format=%H".into(), "-n1".into(), format!("--before=@{}", cutoff.saturating_sub(1))];
                if let Some(q) = search_q {
                    probe_args.push(format!("--grep={q}"));
                    probe_args.push("--regexp-ignore-case".into());
                }
                !run_git_log(repo, &probe_args, &target).trim().is_empty()
            }
        }
    };
    // When clipped by `since_days`, drop parents outside the loaded window from graph layout so
    // cut-off branches don't leak dead vertical lanes all the way down the graph.
    let (rows, lanes) = if since_cutoff.is_some() {
        let clipped_parents: Vec<Vec<String>> = entries
            .iter()
            .map(|e| e.1.iter().filter(|p| entry_hashes.contains(p.as_str())).cloned().collect())
            .collect();
        graph::layout(entries.iter().zip(clipped_parents.iter()).map(|(e, p)| (e.0.as_str(), p.as_slice())))
    } else {
        // With a search filter the parent chain is broken; layout is still valid but sparse.
        graph::layout(entries.iter().map(|e| (e.0.as_str(), e.1.as_slice())))
    };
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
            refs: parse_refs(&refs, include_remotes, allowed_refs.as_ref()),
            subject,
            graph,
        })
        .collect();
    Ok(LogResult { commits, lanes, has_more, has_older, head })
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
        fn commit_at(&self, file: &str, content: &str, msg: &str, ts: i64) -> String {
            std::fs::write(self.0.join(file), content).unwrap();
            self.git(&["add", "-A"]);
            let date = format!("{ts} +0000");
            let out = crate::proc::command("git")
                .current_dir(&self.0)
                .args(["commit", "-q", "-m", msg])
                .env("GIT_AUTHOR_DATE", &date)
                .env("GIT_COMMITTER_DATE", &date)
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("LC_ALL", "C")
                .output()
                .unwrap();
            assert!(out.status.success(), "commit_at failed: {}", String::from_utf8_lossy(&out.stderr));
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

    fn all_ref_names(res: &LogResult) -> Vec<&str> {
        res.commits.iter().flat_map(|c| c.refs.iter().map(|r| r.name.as_str())).collect()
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

        // include_remotes = false -> remote-only commit and remote ref badges excluded.
        let res_no_rem = log(&r.0, None, false, None, None, 100, None).unwrap();
        let s_no_rem = subjects(&res_no_rem);
        assert!(s_no_rem.contains(&"base"));
        assert!(s_no_rem.contains(&"local-only"));
        assert!(!s_no_rem.contains(&"remote-only"));
        assert!(!has_remote_ref(&res_no_rem));

        // include_remotes = true -> remote-only commit and remote ref badges included.
        let res_rem = log(&r.0, None, true, None, None, 100, None).unwrap();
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
        let res_a = log(&r.0, Some(&refs_a), false, None, None, 100, None).unwrap();
        assert_eq!(subjects(&res_a), vec!["commit-a", "base"]);
        assert!(!has_remote_ref(&res_a));

        // branch-a + branch-b selected
        let refs_ab = vec!["refs/heads/branch-a".to_string(), "refs/heads/branch-b".to_string()];
        let res_ab = log(&r.0, Some(&refs_ab), false, None, None, 100, None).unwrap();
        let s_ab = subjects(&res_ab);
        assert_eq!(s_ab.len(), 3);
        assert!(s_ab.contains(&"commit-a"));
        assert!(s_ab.contains(&"commit-b"));
        assert!(s_ab.contains(&"base"));

        // branch-a + remote branch-c: hidden when include_remotes = false, shown when true
        let refs_ar = vec!["refs/heads/branch-a".to_string(), "refs/remotes/origin/branch-c".to_string()];
        let res_ar_off = log(&r.0, Some(&refs_ar), false, None, None, 100, None).unwrap();
        assert_eq!(subjects(&res_ar_off), vec!["commit-a", "base"]);
        assert!(!has_remote_ref(&res_ar_off));

        let res_ar_on = log(&r.0, Some(&refs_ar), true, None, None, 100, None).unwrap();
        let s_ar_on = subjects(&res_ar_on);
        assert_eq!(s_ar_on.len(), 3);
        assert!(s_ar_on.contains(&"commit-a"));
        assert!(s_ar_on.contains(&"commit-remote-c"));
        assert!(has_remote_ref(&res_ar_on));

        // Empty selection returns empty commit list cleanly
        let empty: Vec<String> = vec![];
        let res_empty = log(&r.0, Some(&empty), false, None, None, 100, None).unwrap();
        assert!(res_empty.commits.is_empty());

        // Stale/deleted ref in selection does not break remaining valid refs
        let refs_stale = vec!["refs/heads/branch-a".to_string(), "refs/heads/deleted".to_string()];
        let res_stale = log(&r.0, Some(&refs_stale), false, None, None, 100, None).unwrap();
        assert_eq!(subjects(&res_stale), vec!["commit-a", "base"]);

        // Current branch (HEAD = main) hides remote ref badges when include_remotes = false
        let head_ref = vec!["HEAD".to_string()];
        let res_head_off = log(&r.0, Some(&head_ref), false, None, None, 100, None).unwrap();
        assert_eq!(subjects(&res_head_off), vec!["base"]);
        assert!(!has_remote_ref(&res_head_off));
        let res_head_on = log(&r.0, Some(&head_ref), true, None, None, 100, None).unwrap();
        assert!(has_remote_ref(&res_head_on));
    }

    #[test]
    fn active_days_filters_branches_by_recency_and_keeps_ancestors() {
        let r = TempRepo::new("active-days");
        let now: i64 = 1_800_000_000;
        let day = 86_400;

        // Base commit is 60 days old; main stays on base (stale)
        let base = r.commit_at("base", "0", "base-60d", now - 60 * day);
        r.git(&["update-ref", "refs/remotes/origin/stale-base", &base]);

        // Local branch with commit 3 days ago
        r.git(&["checkout", "-q", "-b", "recent-3d"]);
        r.commit_at("d3", "1", "commit-3d", now - 3 * day);

        // Remote branch with commit 5 days ago
        r.git(&["checkout", "-q", "main"]);
        r.git(&["checkout", "-q", "-b", "tmp-rem-5d"]);
        let rem5 = r.commit_at("r5", "1", "remote-5d", now - 5 * day);
        r.git(&["update-ref", "refs/remotes/origin/rem-5d", &rem5]);
        r.git(&["checkout", "-q", "main"]);
        r.git(&["branch", "-q", "-D", "tmp-rem-5d"]);

        // Local branch with commit 10 days ago (within 15d, outside 7d)
        r.git(&["checkout", "-q", "-b", "mid-10d"]);
        r.commit_at("d10", "1", "commit-10d", now - 10 * day);

        // Remote branch with commit 20 days ago (within 30d, outside 15d)
        r.git(&["checkout", "-q", "main"]);
        r.git(&["checkout", "-q", "-b", "tmp-rem-20d"]);
        let rem20 = r.commit_at("r20", "1", "remote-20d", now - 20 * day);
        r.git(&["update-ref", "refs/remotes/origin/rem-20d", &rem20]);
        r.git(&["checkout", "-q", "main"]);
        r.git(&["branch", "-q", "-D", "tmp-rem-20d"]);

        // Local branch with commit 45 days ago (only in unlimited)
        r.git(&["checkout", "-q", "-b", "old-45d"]);
        r.commit_at("d45", "1", "commit-45d", now - 45 * day);

        // Leave HEAD on stale main (60d old)
        r.git(&["checkout", "-q", "main"]);

        // 7 days with remotes (no since_days cutoff): recent-3d + origin/rem-5d + their shared ancestor base-60d
        let res_7 = log_at(&r.0, None, true, Some(7), None, 100, None, now).unwrap();
        let s7 = subjects(&res_7);
        assert!(s7.contains(&"commit-3d"));
        assert!(s7.contains(&"remote-5d"));
        assert!(s7.contains(&"base-60d"));
        assert!(!s7.contains(&"commit-10d"));
        assert!(!s7.contains(&"remote-20d"));
        assert!(!s7.contains(&"commit-45d"));
        assert!(!res_7.has_older);
        // Filtered-out branch refs (main, origin/stale-base) and HEAD->main must not pollute base-60d
        let refs7 = all_ref_names(&res_7);
        assert!(refs7.contains(&"recent-3d"));
        assert!(refs7.contains(&"origin/rem-5d"));
        assert!(!refs7.contains(&"main"));
        assert!(!refs7.contains(&"HEAD"));
        assert!(!refs7.contains(&"origin/stale-base"));

        // 7 days without remotes: only recent-3d + base-60d
        let res_7_local = log_at(&r.0, None, false, Some(7), None, 100, None, now).unwrap();
        let s7_local = subjects(&res_7_local);
        assert!(s7_local.contains(&"commit-3d"));
        assert!(s7_local.contains(&"base-60d"));
        assert!(!s7_local.contains(&"remote-5d"));
        assert!(!has_remote_ref(&res_7_local));

        // 15 days with remotes: adds mid-10d
        let res_15 = log_at(&r.0, None, true, Some(15), None, 100, None, now).unwrap();
        let s15 = subjects(&res_15);
        assert!(s15.contains(&"commit-3d"));
        assert!(s15.contains(&"remote-5d"));
        assert!(s15.contains(&"commit-10d"));
        assert!(!s15.contains(&"remote-20d"));
        assert!(!s15.contains(&"commit-45d"));

        // 30 days with remotes: adds origin/rem-20d
        let res_30 = log_at(&r.0, None, true, Some(30), None, 100, None, now).unwrap();
        let s30 = subjects(&res_30);
        assert!(s30.contains(&"commit-3d"));
        assert!(s30.contains(&"remote-5d"));
        assert!(s30.contains(&"commit-10d"));
        assert!(s30.contains(&"remote-20d"));
        assert!(!s30.contains(&"commit-45d"));

        // Unlimited (None): shows everything including old-45d and stale refs
        let res_all = log_at(&r.0, None, true, None, None, 100, None, now).unwrap();
        let sall = subjects(&res_all);
        assert!(sall.contains(&"commit-45d"));
        assert!(all_ref_names(&res_all).contains(&"main"));
        assert!(all_ref_names(&res_all).contains(&"HEAD"));

        // Narrow window with no matching branches returns empty cleanly
        let res_none = log_at(&r.0, None, true, Some(1), None, 100, None, now).unwrap();
        assert!(res_none.commits.is_empty());
        assert!(!res_none.has_older);
    }

    #[test]
    fn since_days_truncates_commits_reports_has_older_and_clips_lanes() {
        let r = TempRepo::new("since-days");
        let now: i64 = 1_800_000_000;
        let day = 86_400;

        // 100d -> 45d -> 20d -> 3d on main
        r.commit_at("a", "1", "c-100d", now - 100 * day);
        r.commit_at("a", "2", "c-45d", now - 45 * day);
        r.commit_at("a", "3", "c-20d", now - 20 * day);
        r.commit_at("a", "4", "c-3d", now - 3 * day);

        // Second active branch forked from c-100d (parent outside 30d window)
        r.git(&["checkout", "-q", "-b", "side-2d", "HEAD~3"]);
        r.commit_at("b", "1", "side-2d", now - 2 * day);
        r.git(&["checkout", "-q", "main"]);

        // 1 month (30 days): includes c-3d, c-20d, side-2d; excludes c-45d and c-100d; has_older = true
        let m1 = log_at(&r.0, None, true, Some(7), Some(30), 100, None, now).unwrap();
        let s1 = subjects(&m1);
        assert!(s1.contains(&"c-3d"));
        assert!(s1.contains(&"c-20d"));
        assert!(s1.contains(&"side-2d"));
        assert!(!s1.contains(&"c-45d"));
        assert!(!s1.contains(&"c-100d"));
        assert!(m1.has_older);
        // Cut-off parents shouldn't leak parallel lanes: side-2d's lane frees immediately so lanes stays 1
        assert_eq!(m1.lanes, 1);

        // 2 months (60 days): now includes c-45d; c-100d still excluded -> has_older = true
        let m2 = log_at(&r.0, None, true, Some(7), Some(60), 100, None, now).unwrap();
        let s2 = subjects(&m2);
        assert!(s2.contains(&"c-45d"));
        assert!(!s2.contains(&"c-100d"));
        assert!(m2.has_older);

        // 4 months (120 days): includes root c-100d -> no older commits remain -> has_older = false
        let m4 = log_at(&r.0, None, true, Some(7), Some(120), 100, None, now).unwrap();
        let s4 = subjects(&m4);
        assert!(s4.contains(&"c-100d"));
        assert!(!m4.has_older);

        // Branch with only old commits (>30d) under current-branch mode: empty in 1-month window, has_older = true
        r.git(&["checkout", "-q", "-b", "old-only", "HEAD~3"]);
        let head_ref = vec!["HEAD".to_string()];
        let old_m1 = log_at(&r.0, Some(&head_ref), true, None, Some(30), 100, None, now).unwrap();
        assert!(old_m1.commits.is_empty());
        assert!(old_m1.has_older);
    }
}
