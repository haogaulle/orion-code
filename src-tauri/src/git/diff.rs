use super::{git, has_head};
use crate::error::Result;
use std::path::Path;

const MAX_DIFF: usize = 1_500_000;

fn cap(mut s: String) -> String {
    if s.len() > MAX_DIFF {
        let mut cut = MAX_DIFF;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n… (diff truncated)\n");
    }
    s
}

/// Diff of a working-tree file against HEAD (covers staged + unstaged);
/// synthesises an all-added diff for untracked files.
pub fn working_file_diff(repo: &Path, file: &str) -> Result<String> {
    let tracked = super::git_ok(repo, &["ls-files", "--error-unmatch", "--", file]);
    if tracked {
        let args: Vec<&str> = if has_head(repo) {
            vec!["diff", "HEAD", "-M", "--", file]
        } else {
            vec!["diff", "--cached", "--", file]
        };
        return Ok(cap(git(repo, &args)?));
    }
    let p = repo.join(file);
    if !p.exists() {
        return Ok(String::new());
    }
    let bytes = std::fs::read(&p)?;
    if bytes.contains(&0) {
        return Ok(format!("diff --git a/{file} b/{file}\nnew file\nBinary file\n"));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = format!(
        "diff --git a/{file} b/{file}\nnew file mode 100644\n--- /dev/null\n+++ b/{file}\n@@ -0,0 +1,{} @@\n",
        lines.len()
    );
    for l in lines {
        out.push('+');
        out.push_str(l);
        out.push('\n');
    }
    Ok(cap(out))
}

/// Diff of one file within a commit (against its first parent).
pub fn commit_file_diff(repo: &Path, hash: &str, file: &str) -> Result<String> {
    Ok(cap(git(repo, &["show", "--format=", "-M", "--diff-merges=first-parent", hash, "--", file])?))
}
