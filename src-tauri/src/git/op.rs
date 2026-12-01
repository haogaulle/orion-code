//! An operation stopped half-way (merge, rebase, cherry-pick, revert), usually
//! on conflicts: what it is, and how to resolve, continue, skip or abort it.

use super::{git, git_bytes};
use crate::bail;
use crate::error::Result;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RepoOp {
    /// "merging" | "rebasing" | "cherry-picking" | "reverting"
    pub kind: String,
    /// Short hash of the commit being applied (merge: the merged head).
    pub commit: Option<String>,
    /// Its subject; for a merge, the branch being merged when known.
    pub subject: Option<String>,
    /// Rebase / multi-commit pick: the current step and the total.
    pub step: Option<u32>,
    pub total: Option<u32>,
    /// Rebase: the branch being rebased.
    pub head_name: Option<String>,
    /// Rebase: the short hash it is being rebased onto.
    pub onto: Option<String>,
    /// The message the commit made by "continue" will get, comments stripped.
    pub message: String,
    /// Whether "continue" can take a different message.
    pub message_editable: bool,
    /// Unmerged paths left.
    pub conflicts: u32,
}

/// The repository's (per-worktree) git directory.
pub fn git_dir(repo: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(git(repo, &["rev-parse", "--absolute-git-dir"])?.trim()))
}

/// Which operation is in progress, from the marker files git leaves behind.
pub fn kind_in(gd: &Path) -> Option<&'static str> {
    if gd.join("rebase-merge").exists() || gd.join("rebase-apply").exists() {
        // A rebase that stopped on a conflicting pick also has CHERRY_PICK_HEAD-like
        // state; the rebase is what the user has to continue.
        Some("rebasing")
    } else if gd.join("MERGE_HEAD").exists() {
        Some("merging")
    } else if gd.join("CHERRY_PICK_HEAD").exists() {
        Some("cherry-picking")
    } else if gd.join("REVERT_HEAD").exists() {
        Some("reverting")
    } else {
        // A multi-commit cherry-pick/revert between picks (e.g. after a skip).
        let todo = std::fs::read_to_string(gd.join("sequencer").join("todo")).unwrap_or_default();
        match todo.split_whitespace().next() {
            Some("pick" | "p") => Some("cherry-picking"),
            Some("revert") => Some("reverting"),
            _ => None,
        }
    }
}

pub fn kind(repo: &Path) -> Option<&'static str> {
    git_dir(repo).ok().and_then(|g| kind_in(&g))
}

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// A commit message as git would keep it: comment lines and surrounding blank lines dropped.
fn strip_comments(msg: &str) -> String {
    let lines: Vec<&str> = msg.lines().filter(|l| !l.starts_with('#')).map(str::trim_end).collect();
    let text = lines.join("\n");
    text.trim_matches('\n').to_string()
}

fn short(repo: &Path, rev: &str) -> Option<String> {
    git(repo, &["rev-parse", "--short", rev]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn subject_of(repo: &Path, rev: &str) -> Option<String> {
    git(repo, &["log", "-1", "--format=%s", rev, "--"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Unmerged paths (relative to the repo root).
pub fn unmerged(repo: &Path) -> Result<Vec<String>> {
    let raw = git_bytes(repo, &["diff", "--name-only", "--diff-filter=U", "-z"])?;
    let mut v: Vec<String> = raw.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect();
    v.dedup();
    Ok(v)
}

/// Whether a file still holds conflict markers (`<<<<<<<` ... `>>>>>>>` at line starts).
pub fn has_markers(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() || meta.len() > 16_000_000 {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else { return false };
    let is_marker = |line: &[u8], c: u8| line.len() >= 7 && line[..7].iter().all(|b| *b == c) && line.get(7).map_or(true, |b| *b == b' ' || *b == b'\r');
    let (mut open, mut close) = (false, false);
    for line in bytes.split(|b| *b == b'\n') {
        open |= is_marker(line, b'<');
        close |= is_marker(line, b'>');
        if open && close {
            return true;
        }
    }
    false
}

pub fn detect(repo: &Path) -> Result<Option<RepoOp>> {
    let gd = git_dir(repo)?;
    let Some(kind) = kind_in(&gd) else { return Ok(None) };
    let conflicts = unmerged(repo).map(|v| v.len() as u32).unwrap_or(0);
    let merge_msg = read(&gd.join("MERGE_MSG")).map(|m| strip_comments(&m)).unwrap_or_default();
    let mut op = RepoOp {
        kind: kind.into(),
        commit: None,
        subject: None,
        step: None,
        total: None,
        head_name: None,
        onto: None,
        message: merge_msg,
        message_editable: true,
        conflicts,
    };
    match kind {
        "rebasing" => {
            let (dir, merge_backend) = if gd.join("rebase-merge").exists() { (gd.join("rebase-merge"), true) } else { (gd.join("rebase-apply"), false) };
            let num = |f: &str| read(&dir.join(f)).and_then(|s| s.parse().ok());
            (op.step, op.total) = if merge_backend { (num("msgnum"), num("end")) } else { (num("next"), num("last")) };
            op.head_name = read(&dir.join("head-name")).map(|h| h.trim_start_matches("refs/heads/").to_string()).filter(|h| h != "detached HEAD");
            op.onto = read(&dir.join("onto")).and_then(|o| short(repo, &o));
            let stopped = read(&dir.join("stopped-sha")).or_else(|| read(&dir.join("original-commit")));
            if let Some(sha) = stopped.as_deref().or(gd.join("REBASE_HEAD").exists().then_some("REBASE_HEAD")) {
                op.commit = short(repo, sha);
                op.subject = subject_of(repo, sha);
            }
            if merge_backend {
                if let Some(m) = read(&dir.join("message")) {
                    op.message = strip_comments(&m);
                }
            } else {
                // `git am`-style rebase: the message comes from the patch.
                op.message_editable = false;
            }
        }
        "merging" => {
            if let Some(head) = read(&gd.join("MERGE_HEAD")) {
                let first = head.lines().next().unwrap_or_default().to_string();
                op.commit = short(repo, &first);
            }
            // "Merge branch 'x' into y" / "Merge remote-tracking branch 'origin/x'"
            op.subject = op.message.lines().next().and_then(|l| {
                let a = l.find('\'')?;
                let b = l[a + 1..].find('\'')?;
                Some(l[a + 1..a + 1 + b].to_string())
            });
        }
        _ => {
            let head = if kind == "cherry-picking" { "CHERRY_PICK_HEAD" } else { "REVERT_HEAD" };
            if gd.join(head).exists() {
                op.commit = short(repo, head);
                op.subject = subject_of(repo, head);
            }
            // The sequencer's todo holds the current commit and the ones after it.
            let todo = std::fs::read_to_string(gd.join("sequencer").join("todo")).unwrap_or_default();
            let left = todo.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).count() as u32;
            let done = std::fs::read_to_string(gd.join("sequencer").join("done")).unwrap_or_default();
            let done = done.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).count() as u32;
            if left + done > 1 {
                op.total = Some(left + done);
                op.step = Some(done + 1);
            }
            if !gd.join(head).exists() {
                // Between picks: nothing to commit, "continue" moves on.
                op.message_editable = false;
            }
        }
    }
    Ok(Some(op))
}

/// Run git with a no-op editor, so "continue" never waits for one.
fn git_no_editor(repo: &Path, args: &[&str]) -> Result<String> {
    let out = crate::proc::command("git")
        .current_dir(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", ":")
        .env("LC_ALL", "C")
        .output()?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = [err, stdout].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
        bail!("git {}: {}", args.first().copied().unwrap_or(""), msg);
    }
    Ok(stdout)
}

fn none_in_progress() -> crate::error::AppError {
    crate::error::AppError::Msg("当前没有进行中的合并、变基、cherry-pick 或回滚".into())
}

/// Stage paths given as literal pathspecs (deletions included).
fn add_paths(repo: &Path, files: &[String]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let mut args = vec!["add", "-A", "--"];
    let specs: Vec<String> = files.iter().map(|f| format!(":(literal){f}")).collect();
    args.extend(specs.iter().map(String::as_str));
    git(repo, &args)?;
    Ok(())
}

/// Resolve conflicted files: "mark" stages them as they are on disk; "ours" /
/// "theirs" take that side's version whole (removing the file where that side deleted it).
pub fn resolve(repo: &Path, files: &[String], side: &str) -> Result<()> {
    match side {
        "mark" => add_paths(repo, files),
        "ours" | "theirs" => {
            let stage = if side == "ours" { "2" } else { "3" };
            for f in files {
                let spec = format!(":(literal){f}");
                let stages = git(repo, &["ls-files", "-u", "--", &spec])?;
                let present = stages.lines().any(|l| l.split('\t').next().and_then(|m| m.split_whitespace().nth(2)) == Some(stage));
                if present {
                    git(repo, &["checkout", &format!("--{side}"), "--", &spec])?;
                    git(repo, &["add", "--", &spec])?;
                } else if !stages.trim().is_empty() {
                    // That side deleted the file.
                    git(repo, &["rm", "-q", "--ignore-unmatch", "--", &spec])?;
                } else {
                    bail!("{f} 不是冲突文件");
                }
            }
            Ok(())
        }
        _ => bail!("未知的解决方式: {side}"),
    }
}

/// Finish the current step: stage the conflicted files (refusing while any still
/// holds conflict markers), take `message` if given, then continue the operation.
pub fn continue_op(repo: &Path, message: Option<String>) -> Result<String> {
    let gd = git_dir(repo)?;
    let kind = kind_in(&gd).ok_or_else(none_in_progress)?;
    let left = unmerged(repo)?;
    let marked: Vec<&String> = left.iter().filter(|f| has_markers(&repo.join(f.as_str()))).collect();
    if !marked.is_empty() {
        let list = marked.iter().take(8).map(|f| format!("  {f}")).collect::<Vec<_>>().join("\n");
        let more = if marked.len() > 8 { format!("\n  …共 {} 个", marked.len()) } else { String::new() };
        bail!("以下文件仍有冲突标记（<<<<<<< / >>>>>>>），请先解决或选择采用某一方：\n{list}{more}");
    }
    add_paths(repo, &left)?;
    if let Some(m) = message.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()) {
        let text = format!("{m}\n");
        if kind == "rebasing" {
            let dir = gd.join("rebase-merge");
            if dir.exists() {
                std::fs::write(dir.join("message"), &text)?;
            }
        }
        std::fs::write(gd.join("MERGE_MSG"), &text)?;
    }
    let before = detect(repo)?;
    let res = match kind {
        // The no-op editor makes git strip the "# Conflicts:" comments from MERGE_MSG.
        "merging" => git_no_editor(repo, &["commit"]),
        "rebasing" => git_no_editor(repo, &["rebase", "--continue"]),
        "cherry-picking" => continue_or_explain(repo, &["cherry-pick", "--continue"]),
        _ => continue_or_explain(repo, &["revert", "--continue"]),
    };
    moved_on(repo, before, res)
}

/// A rebase or multi-commit pick that goes on to a commit which conflicts again
/// exits non-zero, yet the step asked for was done: that is no error.
fn moved_on(repo: &Path, before: Option<RepoOp>, res: Result<String>) -> Result<String> {
    let err = match res {
        Ok(out) => return Ok(out),
        Err(e) => e,
    };
    match detect(repo) {
        Ok(Some(now)) if now.conflicts > 0 && before.map_or(true, |b| (b.step, &b.commit) != (now.step, &now.commit)) => Ok(String::new()),
        _ => Err(err),
    }
}

/// Cherry-pick / revert refuse to make an empty commit; say what to do instead.
fn continue_or_explain(repo: &Path, args: &[&str]) -> Result<String> {
    git_no_editor(repo, args).map_err(|e| {
        let s = e.to_string();
        if s.contains("now empty") || s.contains("nothing to commit") {
            crate::error::AppError::Msg("解决冲突后该提交已没有任何改动，可选择「跳过」该提交".into())
        } else {
            e
        }
    })
}

pub fn skip(repo: &Path) -> Result<String> {
    let before = detect(repo)?;
    let res = match kind(repo).ok_or_else(none_in_progress)? {
        "rebasing" => git_no_editor(repo, &["rebase", "--skip"]),
        "cherry-picking" => git_no_editor(repo, &["cherry-pick", "--skip"]),
        "reverting" => git_no_editor(repo, &["revert", "--skip"]),
        _ => bail!("合并不能跳过，只能继续或中止"),
    };
    moved_on(repo, before, res)
}

pub fn abort(repo: &Path) -> Result<String> {
    match kind(repo).ok_or_else(none_in_progress)? {
        "rebasing" => git(repo, &["rebase", "--abort"]),
        "merging" => git(repo, &["merge", "--abort"]),
        "cherry-picking" => git(repo, &["cherry-pick", "--abort"]),
        _ => git(repo, &["revert", "--abort"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Repo(PathBuf);
    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    impl Repo {
        fn g(&self, args: &[&str]) -> String {
            git(&self.0, args).unwrap()
        }
        fn try_g(&self, args: &[&str]) -> bool {
            git(&self.0, args).is_ok()
        }
        fn write(&self, f: &str, s: &str) {
            std::fs::write(self.0.join(f), s).unwrap();
        }
        fn read(&self, f: &str) -> String {
            std::fs::read_to_string(self.0.join(f)).unwrap()
        }
        fn log(&self, n: &str) -> Vec<String> {
            self.g(&["log", "--format=%s", "-n", n]).lines().map(String::from).collect()
        }
    }

    /// main: base → "main change" (f=main); feat: base → "feat one" (f=feat1) → "feat two" (adds g).
    fn setup(tag: &str) -> Repo {
        let dir = std::env::temp_dir().join(format!("orion-op-{tag}-{}", crate::store::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.g(&["init", "-q", "-b", "main"]);
        r.g(&["config", "user.email", "t@example.com"]);
        r.g(&["config", "user.name", "t"]);
        r.g(&["config", "core.autocrlf", "false"]);
        r.write("f", "base\n");
        r.g(&["add", "-A"]);
        r.g(&["commit", "-q", "-m", "base"]);
        r.g(&["switch", "-q", "-c", "feat"]);
        r.write("f", "feat1\n");
        r.g(&["commit", "-q", "-am", "feat one"]);
        r.write("g", "g\n");
        r.g(&["add", "g"]);
        r.g(&["commit", "-q", "-m", "feat two"]);
        r.g(&["switch", "-q", "main"]);
        r.write("f", "main\n");
        r.g(&["commit", "-q", "-am", "main change"]);
        r
    }

    #[test]
    fn markers_are_found_only_at_line_starts() {
        let dir = std::env::temp_dir().join(format!("orion-markers-{}", crate::store::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x");
        std::fs::write(&p, "a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> feat\n").unwrap();
        assert!(has_markers(&p));
        std::fs::write(&p, "a\r\n<<<<<<<\r\nb\r\n>>>>>>>\r\n").unwrap();
        assert!(has_markers(&p));
        std::fs::write(&p, "x <<<<<<< y\n>>>>>>> only close\n").unwrap();
        assert!(!has_markers(&p));
        std::fs::write(&p, "<<<<<<<< eight\n>>>>>>>> eight\n").unwrap();
        assert!(!has_markers(&p));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_conflict_continues_with_edited_message() {
        let r = setup("merge");
        assert!(!r.try_g(&["merge", "--no-edit", "feat"]));
        let op = detect(&r.0).unwrap().unwrap();
        assert_eq!(op.kind, "merging");
        assert_eq!(op.subject.as_deref(), Some("feat"));
        assert_eq!(op.conflicts, 1);
        assert!(op.message.starts_with("Merge branch 'feat'") && !op.message.contains('#'));
        // Markers left: continue refuses.
        assert!(continue_op(&r.0, None).unwrap_err().to_string().contains("f"));
        r.write("f", "both\n");
        continue_op(&r.0, Some("merged it".into())).unwrap();
        assert!(detect(&r.0).unwrap().is_none());
        assert_eq!(r.log("1"), ["merged it"]);
        assert_eq!(r.g(&["rev-list", "--parents", "-n", "1", "HEAD"]).split_whitespace().count(), 3);
    }

    #[test]
    fn merge_default_message_drops_conflict_comments() {
        let r = setup("merge-default");
        assert!(!r.try_g(&["merge", "--no-edit", "feat"]));
        resolve(&r.0, &["f".into()], "theirs").unwrap();
        assert_eq!(r.read("f"), "feat1\n");
        continue_op(&r.0, None).unwrap();
        let msg = r.g(&["log", "-1", "--format=%B"]);
        assert!(msg.starts_with("Merge branch 'feat'") && !msg.contains("Conflicts"), "{msg}");
    }

    #[test]
    fn rebase_steps_through_conflicts() {
        let r = setup("rebase");
        // "feat two" conflicts too: main adds g differently.
        r.write("g", "main g\n");
        r.g(&["add", "g"]);
        r.g(&["commit", "-q", "-m", "main adds g"]);
        r.g(&["switch", "-q", "feat"]);
        assert!(!r.try_g(&["rebase", "main"]));
        let op = detect(&r.0).unwrap().unwrap();
        assert_eq!(op.kind, "rebasing");
        assert_eq!((op.step, op.total), (Some(1), Some(2)));
        assert_eq!(op.head_name.as_deref(), Some("feat"));
        assert_eq!(op.subject.as_deref(), Some("feat one"));
        assert_eq!(op.message, "feat one");
        // During a rebase "ours" is the base being rebased onto.
        resolve(&r.0, &["f".into()], "ours").unwrap();
        assert_eq!(r.read("f"), "main\n");
        r.write("f", "resolved\n");
        resolve(&r.0, &["f".into()], "mark").unwrap();
        // Applies step 1, then stops on step 2: not an error.
        continue_op(&r.0, Some("feat one, rebased".into())).unwrap();
        let op = detect(&r.0).unwrap().unwrap();
        assert_eq!((op.step, op.subject.as_deref()), (Some(2), Some("feat two")));
        skip(&r.0).unwrap();
        assert!(detect(&r.0).unwrap().is_none());
        assert_eq!(r.log("3"), ["feat one, rebased", "main adds g", "main change"]);
        assert_eq!(r.g(&["symbolic-ref", "--short", "HEAD"]).trim(), "feat");
    }

    #[test]
    fn cherry_pick_range_and_empty_pick() {
        let r = setup("pick");
        assert!(!r.try_g(&["cherry-pick", "feat~1", "feat"]));
        let op = detect(&r.0).unwrap().unwrap();
        assert_eq!(op.kind, "cherry-picking");
        assert_eq!((op.step, op.total), (Some(1), Some(2)));
        assert_eq!(op.subject.as_deref(), Some("feat one"));
        // Keeping our side leaves nothing to commit: continue explains, skip moves on.
        resolve(&r.0, &["f".into()], "ours").unwrap();
        let err = continue_op(&r.0, None).unwrap_err().to_string();
        assert!(err.contains("跳过"), "{err}");
        skip(&r.0).unwrap();
        assert!(detect(&r.0).unwrap().is_none());
        assert_eq!(r.log("2"), ["feat two", "main change"]);
    }

    #[test]
    fn cherry_pick_continue_and_abort() {
        let r = setup("pick2");
        assert!(!r.try_g(&["cherry-pick", "feat~1"]));
        r.write("f", "picked\n");
        continue_op(&r.0, Some("picked by hand".into())).unwrap();
        assert_eq!(r.log("1"), ["picked by hand"]);
        r.g(&["reset", "-q", "--hard", "HEAD~1"]);
        assert!(!r.try_g(&["cherry-pick", "feat~1"]));
        abort(&r.0).unwrap();
        assert!(detect(&r.0).unwrap().is_none());
        assert_eq!(r.read("f"), "main\n");
    }

    #[test]
    fn modify_delete_conflict_takes_the_deleting_side() {
        let r = setup("del");
        r.g(&["switch", "-q", "feat"]);
        r.g(&["rm", "-q", "f"]);
        r.g(&["commit", "-q", "-m", "drop f"]);
        r.g(&["switch", "-q", "main"]);
        assert!(!r.try_g(&["merge", "--no-edit", "feat"]));
        resolve(&r.0, &["f".into()], "theirs").unwrap();
        assert!(!r.0.join("f").exists());
        continue_op(&r.0, None).unwrap();
        assert!(!r.g(&["ls-files"]).lines().any(|l| l == "f"));
    }

    #[test]
    fn revert_conflict() {
        let r = setup("revert");
        r.g(&["switch", "-q", "feat"]);
        r.write("f", "feat3\n");
        r.g(&["commit", "-q", "-am", "feat three"]);
        assert!(!r.try_g(&["revert", "--no-edit", "HEAD~2"]));
        let op = detect(&r.0).unwrap().unwrap();
        assert_eq!(op.kind, "reverting");
        assert!(op.message.starts_with("Revert \"feat one\""));
        r.write("f", "fixed\n");
        continue_op(&r.0, None).unwrap();
        assert!(r.log("1")[0].starts_with("Revert \"feat one\""));
    }
}
