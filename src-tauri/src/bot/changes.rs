//! Desktop-only mutation API. The IM dispatcher has no access to approval tokens.
use super::*;
use crate::{
    activity::Lease,
    error::blocking,
    git::{self, git, git_bytes, git_stdin},
    proc, workspace, worktrees,
};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    process::Stdio,
    time::{Duration, Instant},
};

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Fork { source: String },
    Attach { workspace: String },
    Detach { workspace: String },
    Apply { patch: String },
    Test { preset: String },
    Commit { message: String },
    Push,
}
impl Action {
    fn label(&self) -> &'static str {
        match self {
            Self::Fork { .. } => "创建隔离工作树",
            Self::Attach { .. } => "加入工作区",
            Self::Detach { .. } => "移出工作区",
            Self::Apply { .. } => "应用并暂存补丁",
            Self::Test { .. } => "运行测试",
            Self::Commit { .. } => "本地提交",
            Self::Push => "推送分支",
        }
    }
}

#[derive(Clone, PartialEq, serde::Serialize)]
struct Target {
    task: i64,
    sid: String,
    turn: String,
    repo: String,
    source: String,
    path: String,
    branch: String,
    common: String,
    identity: String,
    base: String,
    approved: String,
    tested: String,
}
pub(super) struct Ticket {
    target: Target,
    action: Action,
    fingerprint: String,
    expires: Instant,
}
fn hash(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn rev(p: &Path, what: &str) -> Result<String> {
    Ok(git(p, &["rev-parse", "--verify", what])?.trim().to_string())
}
fn common(p: &Path) -> Result<String> {
    let path = git(
        p,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    Ok(proc::norm(std::fs::canonicalize(path.trim())?))
}
fn identity(p: &Path) -> Result<String> {
    let gitdir = git(p, &["rev-parse", "--absolute-git-dir"])?;
    Ok(serde_json::to_string(&(
        std::fs::canonicalize(p)?,
        std::fs::canonicalize(gitdir.trim())?,
    ))?)
}
fn context(db: &Db, store: &Store, task: i64) -> Result<(SessionMeta, String)> {
    let (sid,turn)=db.query_row("SELECT sid,turn FROM tasks WHERE id=? AND state NOT IN ('running','starting','waiting')",[task],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?.ok_or("请先结束当前任务轮次")?;
    let session = store
        .read(|d| d.sessions.iter().find(|s| s.id == sid).cloned())
        .ok_or("会话已移除")?;
    if session.status == "running" {
        bail!("会话仍在运行")
    }
    Ok((session, turn))
}

fn fork_target(db: &Db, store: &Store, task: i64, source: &str, branch: &str) -> Result<Target> {
    let (m, turn) = context(db, store, task)?;
    if !agent::scope_targets(store, &m.scope)
        .iter()
        .any(|t| t.git_path == source)
    {
        bail!("请选择当前任务范围内的仓库")
    }
    let p = Path::new(source);
    let trees = git::worktrees(p)?;
    let repo = store
        .read(|d| {
            d.repos
                .iter()
                .find(|r| trees.iter().any(|w| worktrees::same_path(&w.path, &r.path)))
                .cloned()
        })
        .ok_or("仓库未导入")?;
    let path = proc::norm(workspace::default_worktree_path(
        Path::new(&repo.path),
        branch,
    ));
    if git::git_ok(
        p,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    ) {
        bail!("分支已存在，请重新预览")
    }
    Ok(Target {
        task,
        sid: m.id,
        turn,
        repo: repo.id,
        source: source.into(),
        path,
        branch: branch.into(),
        common: common(p)?,
        identity: identity(p)?,
        base: rev(p, "HEAD")?,
        approved: String::new(),
        tested: String::new(),
    })
}

fn linked(db: &Db, store: &Store, task: i64, path: &str) -> Result<Target> {
    let (m, turn) = context(db, store, task)?;
    let t=db.query_row("SELECT repo,source,path,branch,common,identity,base,approved,tested FROM branches WHERE task=? AND path=?",params![task,path],|r|Ok(Target{task,sid:m.id,turn,repo:r.get(0)?,source:r.get(1)?,path:r.get(2)?,branch:r.get(3)?,common:r.get(4)?,identity:r.get(5)?,base:r.get(6)?,approved:r.get(7)?,tested:r.get(8)?})).optional()?.ok_or("该工作树不属于此任务")?;
    let repo = store
        .read(|d| d.repos.iter().find(|r| r.id == t.repo).cloned())
        .ok_or("仓库已移除")?;
    let p = Path::new(path);
    if !agent::scope_targets(store, &m.scope)
        .iter()
        .any(|s| s.git_path == t.source)
        || common(Path::new(&repo.path))? != t.common
        || common(p)? != t.common
        || identity(p)? != t.identity
        || git::current_branch(p).as_ref() != Some(&t.branch)
        || !git::worktrees(Path::new(&repo.path))?.iter().any(|w| {
            !w.is_main
                && worktrees::same_path(path, &w.path)
                && w.branch.as_ref() == Some(&t.branch)
        })
    {
        bail!("工作树、所属仓库或分支已变化，请重新创建隔离工作树")
    }
    if git::op::detect(p)?.is_some() {
        bail!("请先在桌面完成当前 Git 操作")
    }
    Ok(t)
}

fn preset_args(name: &str) -> Result<(&'static str, &'static [&'static str])> {
    match name {
        "rust" => Ok(("cargo", &["test", "--locked"])),
        "node" => Ok(("npm", &["test"])),
        "python" => Ok((
            if cfg!(windows) { "python" } else { "python3" },
            &["-m", "unittest", "discover"],
        )),
        "go" => Ok(("go", &["test", "./..."])),
        _ => bail!("请选择已知的测试预设"),
    }
}
fn verify_index(p: &Path) -> Result<String> {
    if !git::git_ok(p, &["diff", "--quiet", "--"])
        || !git_bytes(p, &["ls-files", "--others", "--exclude-standard", "-z"])?.is_empty()
    {
        bail!("检测到未暂存或未跟踪文件。请在桌面检查，主 Bot 不会覆盖或自动收录这些改动。")
    }
    Ok(git(p, &["write-tree"])?.trim().into())
}

fn staged_key(head: &str, tree: &str) -> String {
    format!("{head}/{tree}")
}
fn remote(p: &Path, branch: &str) -> Result<(String, String, String)> {
    let urls = git(p, &["remote", "get-url", "--push", "--all", "origin"])?;
    if urls.lines().count() != 1 {
        bail!("推送需要唯一的 origin 地址")
    }
    let url = urls.trim().to_string();
    let dst = format!("refs/heads/{branch}");
    let refs = git(p, &["ls-remote", "--refs", "--", &url, &dst])
        .map_err(|_| "无法核对远端分支，请检查 origin 和本机登录状态")?;
    let tip = refs.split_whitespace().next().unwrap_or("").to_string();
    if !tip.is_empty() && !git::git_ok(p, &["merge-base", "--is-ancestor", &tip, "HEAD"]) {
        bail!("远端有尚未合入的提交，请先在桌面处理")
    }
    Ok((url, dst, tip))
}
fn display_url(url: &str) -> String {
    let no_query = url.split(['?', '#']).next().unwrap_or("");
    no_query.rsplit('@').next().unwrap_or("").into()
}

fn review(store: &Store, t: &Target, a: &Action) -> Result<(String, String)> {
    let p = if matches!(a, Action::Fork { .. }) {
        Path::new(&t.source)
    } else {
        Path::new(&t.path)
    };
    let head = rev(p, "HEAD")?;
    let tree = if matches!(a, Action::Fork { .. }) {
        String::new()
    } else {
        verify_index(p)?
    };
    let mut detail = format!(
        "T{} · {}\n{}\n分支 {}\nHEAD {}\n",
        t.task,
        a.label(),
        t.path,
        t.branch,
        head
    );
    let mut extra = String::new();
    let diff = || -> Result<String> {
        let raw = git_bytes(
            p,
            &[
                "diff",
                "--cached",
                "--no-ext-diff",
                "--no-textconv",
                "--binary",
                "HEAD",
                "--",
            ],
        )?;
        if raw.len() > 512 * 1024 {
            bail!("差异超过 512 KiB，请在桌面审阅")
        }
        String::from_utf8(raw).map_err(|_| "差异不是 UTF-8，请在桌面审阅".into())
    };
    match a {
        Action::Fork { source } => {
            detail.push_str(&format!("从 {source} 的已提交版本创建，不带入未提交改动。"))
        }
        Action::Attach { workspace } | Action::Detach { workspace } => {
            let w = store
                .read(|d| d.workspaces.iter().find(|w| &w.id == workspace).cloned())
                .ok_or("工作区不存在")?;
            let member = w.items.iter().any(|i| i.path == t.path);
            if member != matches!(a, Action::Detach { .. }) {
                bail!("工作区成员已变化")
            }
            extra = serde_json::to_string(&w)?;
            detail.push_str(&format!(
                "工作区 {}\n仅调整成员引用，不删除工作树。",
                w.name
            ))
        }
        Action::Apply { patch } => {
            field(patch, 262144)?;
            if !patch.starts_with("diff --git ")
                || patch.contains('\0')
                || patch.contains("GIT binary patch")
            {
                bail!("请提供以 diff --git 开头的文本补丁")
            }
            if tree != rev(p, "HEAD^{tree}")? && t.approved != staged_key(&head, &tree) {
                bail!("暂存区有未确认的外部改动")
            }
            git_stdin(p, &["apply", "--check", "--index", "-"], patch)?;
            detail.push_str(&format!("将写入以下改动并暂存\n{patch}"));
        }
        Action::Test { preset } => {
            let (exe, args) = preset_args(preset)?;
            detail.push_str(&format!(
                "{} {}\n将执行此仓库的测试代码，可访问本机环境。超时 10 分钟。\n{}",
                exe,
                args.join(" "),
                diff()?
            ));
        }
        Action::Commit { message } => {
            field(message, 500)?;
            if t.approved != staged_key(&head, &tree) || tree == rev(p, "HEAD^{tree}")? {
                bail!("只能提交本任务已确认且未变更的暂存内容")
            }
            let evidence = t
                .tested
                .strip_prefix(&(t.approved.clone() + " "))
                .unwrap_or("待验证，当前版本没有通过预设测试的记录");
            detail.push_str(&format!("测试状态 · {evidence}\n"));
            detail.push_str(&format!("提交信息\n{message}\n\n{}", diff()?))
        }
        Action::Push => {
            if tree != rev(p, "HEAD^{tree}")? {
                bail!("请先处理剩余暂存内容")
            }
            if t.approved != format!("commit/{head}") {
                bail!("只能推送主 Bot 在此任务中确认的最新提交")
            }
            let (url, dst, tip) = remote(p, &t.branch)?;
            if tip == head {
                bail!("远端已是此提交")
            }
            extra = serde_json::to_string(&(&url, &dst, &tip))?;
            let range = format!("{}..HEAD", if tip.is_empty() { &t.base } else { &tip });
            detail.push_str(&format!(
                "origin · {}\n目标 {}\n远端 {}\n{}",
                display_url(&url),
                dst,
                if tip.is_empty() { "新分支" } else { &tip },
                git(p, &["log", "--oneline", &range])?
            ));
        }
    }
    let digest = hash(serde_json::to_vec(&(t, a, head, tree, extra, &detail))?);
    Ok((digest, detail))
}

fn test_run(p: &Path, name: &str) -> Result<String> {
    let (exe, args) = preset_args(name)?;
    let mut cmd = proc::command(exe);
    cmd.current_dir(p)
        .args(args)
        .env("CI", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn()?;
    fn tail(mut input: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            let mut out = Vec::new();
            while let Ok(n) = input.read(&mut buf) {
                if n == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..n]);
                if out.len() > 16384 {
                    out.drain(..out.len() - 16384);
                }
            }
            String::from_utf8_lossy(&out).into_owned()
        })
    }
    let stdout = tail(child.stdout.take().unwrap());
    let stderr = tail(child.stderr.take().unwrap());
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(600) {
            proc::kill_tree(child.id());
            let _ = child.kill();
            let _ = child.wait();
            bail!("测试超时，已请求停止")
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    for _ in 0..10 {
        if stdout.is_finished() && stderr.is_finished() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = [stdout, stderr]
        .into_iter()
        .filter(|h| h.is_finished())
        .map(|h| h.join().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    if !status.success() {
        bail!("测试未通过 ({status})\n{output}")
    }
    Ok(format!("测试通过 ({status})\n{output}"))
}

fn enact(bot: &Bot, store: &Store, t: &Target, a: &Action, stamp: &str) -> Result<String> {
    let p = Path::new(&t.path);
    let mark = |value: String| {
        bot.with(|db| {
            if db.execute(
                "UPDATE branches SET approved=?,tested='' WHERE task=? AND path=?",
                params![value, t.task, t.path],
            )? != 1
            {
                bail!("任务关联已丢失，请核对工作树")
            }
            Ok(())
        })
    };
    match a {
        Action::Fork { .. } => {
            worktrees::add(
                store,
                &t.source,
                worktrees::AddWorktree {
                    path: t.path.clone(),
                    branch: t.branch.clone(),
                    create_branch: true,
                    base: Some(t.base.clone()),
                    work_dir: None,
                },
            )?;
            let key = identity(p)?;
            bot.with(|db|{
                db.execute("INSERT INTO branches(task,repo,path,branch,base,common,source,identity) VALUES(?,?,?,?,?,?,?,?)",
                 params![t.task,t.repo,t.path,t.branch,t.base,t.common,t.source,key])?;
                Ok(())
            })?;
            Ok(format!("已创建 {}\n{}", t.branch, t.path))
        }
        Action::Attach { workspace } => {
            workspace::add_existing(store, workspace, &t.repo, &t.path)?;
            Ok("已加入工作区".into())
        }
        Action::Detach { workspace } => {
            workspace::remove_item(store, workspace, &t.path, false, false)?;
            Ok("已移出，工作树仍保留".into())
        }
        Action::Apply { patch } => {
            let before = rev(p, "HEAD")?;
            git_stdin(p, &["apply", "--index", "-"], patch)?;
            let tree = verify_index(p)?;
            mark(staged_key(&before, &tree))?;
            Ok(format!(
                "补丁已应用并暂存\n{}",
                git(p, &["diff", "--cached", "--stat"])?
            ))
        }
        Action::Test { preset } => {
            let record = |value: &str| {
                bot.with(|db| {
                    db.execute(
                        "UPDATE branches SET tested=? WHERE task=? AND path=?",
                        params![value, t.task, t.path],
                    )?;
                    Ok(())
                })
            };
            record("")?;
            let result = test_run(p, preset)?;
            if review(store, t, a)?.0 != stamp {
                bail!("运行测试后代码已变化，请检查并重新验证")
            }
            let (exe, args) = preset_args(preset)?;
            record(&format!(
                "{} {} {} 已通过",
                staged_key(&rev(p, "HEAD")?, &verify_index(p)?),
                exe,
                args.join(" ")
            ))?;
            Ok(result)
        }
        Action::Commit { message } => {
            let tree = verify_index(p)?;
            let before = rev(p, "HEAD")?;
            if staged_key(&before, &tree) != t.approved {
                bail!("提交预览已变化")
            }
            git(p, &["commit", "-m", message])?;
            let head = rev(p, "HEAD")?;
            if rev(p, "HEAD^{tree}")? != tree || rev(p, "HEAD^")? != before {
                bail!("提交已生成，但与预览不一致。请在桌面复核，不会自动推送。")
            }
            mark(format!("commit/{head}"))?;
            Ok(format!("已在 {} 提交 {head}", t.branch))
        }
        Action::Push => {
            let head = rev(p, "HEAD")?;
            if t.approved != format!("commit/{head}") {
                bail!("提交已变化")
            }
            let dst = format!("{head}:refs/heads/{}", t.branch);
            git(p, &["push", "--no-follow-tags", "origin", &dst])
                .map_err(|_| "推送未确认，请核对远端后再决定是否重试")?;
            Ok(format!("已推送 {head} 到 origin/{}", t.branch))
        }
    }
}

fn preview(bot: &Bot, store: &Store, task: i64, path: &str, action: Action) -> Result<Value> {
    let branch = format!("oc/t{}-{}", task, &new()[..8]);
    let target = bot.with(|db| match &action {
        Action::Fork { source } => fork_target(db, store, task, source, &branch),
        _ => linked(db, store, task, path),
    })?;
    let (fingerprint, detail) = review(store, &target, &action)?;
    let op = action.label();
    let token = new();
    let mut approvals = bot.approvals.lock();
    approvals.retain(|_, p| p.expires > Instant::now());
    if approvals.len() >= 64 {
        bail!("待处理预览过多，请先处理或等待过期")
    }
    approvals.insert(
        token.clone(),
        Ticket {
            target,
            action,
            fingerprint,
            expires: Instant::now() + Duration::from_secs(300),
        },
    );
    Ok(json!({"token":token,"title":op,"detail":detail}))
}

fn execute(bot: &Bot, store: &Store, id: &str) -> Result<String> {
    let ticket = bot
        .approvals
        .lock()
        .remove(id)
        .ok_or("审批不存在、已消费或已经重启")?;
    if ticket.expires <= Instant::now() {
        bail!("审批已过期，请重新预览")
    }
    let t = &ticket.target;
    let a = &ticket.action;
    let mut paths = vec![t.path.clone()];
    if matches!(a, Action::Fork { .. }) {
        paths.push(t.source.clone());
    }
    if matches!(
        a,
        Action::Fork { .. } | Action::Commit { .. } | Action::Push
    ) {
        paths.push(t.common.clone());
    }
    let _lease = Lease::take(paths)?;
    let fresh = bot.with(|db| match a {
        Action::Fork { source } => fork_target(db, store, t.task, source, &t.branch),
        _ => linked(db, store, t.task, &t.path),
    })?;
    if fresh != *t || review(store, t, a)?.0 != ticket.fingerprint {
        bail!("代码、任务或授权目标已变化，原审批作废")
    }
    bot.with(|db| {
        db.execute(
            "INSERT INTO operations SELECT ?,?,?,?,?,'running','',? FROM tasks WHERE id=? AND sid=? AND turn=? AND state NOT IN ('running','starting','waiting')",
            params![id, t.task, t.path, a.label(), ticket.fingerprint, now_ms(),t.task,t.sid,t.turn],
        )?;
        if db.changes()!=1 {bail!("任务轮次已变化，请重新预览")}
        Ok(())
    })?;
    let result = enact(bot, store, t, a, &ticket.fingerprint);
    let state = if result.is_ok() { "done" } else { "failed" };
    let path = Path::new(&t.path);
    let status = if path.is_dir() {
        git(path, &["status", "--short", "--untracked-files=all"])
            .unwrap_or_else(|_| "请核对工作树".into())
    } else {
        "工作树未创建或已移除".into()
    };
    let label = match a {
        Action::Test { preset } => format!("{} · {preset}", a.label()),
        _ => a.label().to_owned(),
    };
    let summary = agent::item::clip(
        &format!(
            "{} · {}\n{}",
            label,
            if result.is_ok() {
                "完成"
            } else {
                "未确认成功，请核对"
            },
            status
        ),
        2048,
    );
    bot.with(|db| {
        transact(db, |db| {
            db.execute(
                "UPDATE operations SET state=?,summary=?,at=? WHERE id=?",
                params![state, summary, now_ms(), id],
            )?;
            protocol::notify(
                db,
                t.task,
                &format!(
                    "T{} · {} · {}",
                    t.task,
                    a.label(),
                    if result.is_ok() {
                        "完成"
                    } else {
                        "请回桌面核对"
                    }
                ),
            )?;
            Ok(())
        })
    })?;
    result.map_err(|e| format!("{e}\n{}\n{summary}", t.path).into())
}

#[tauri::command]
pub async fn bot_preview(app: AppHandle, task: i64, path: String, action: Action) -> Result<Value> {
    blocking(move || {
        preview(
            &app.state::<Bot>(),
            &app.state::<Store>(),
            task,
            &path,
            action,
        )
    })
    .await
}
#[tauri::command]
pub async fn bot_execute(app: AppHandle, token: String) -> Result<String> {
    blocking(move || execute(&app.state::<Bot>(), &app.state::<Store>(), &token)).await
}
#[tauri::command]
pub async fn bot_draft(
    app: AppHandle,
    task: i64,
    path: String,
    instruction: String,
) -> Result<String> {
    let store = app.state::<Store>();
    let bot = app.state::<Bot>();
    let (m, goal, note, prefs) = bot.with(|db| {
        linked(db, &store, task, &path)?;
        let (m, _) = context(db, &store, task)?;
        let prefs = preferences(db, &m.scope)? + &knowledge::recall(db, &store, &m.scope)?;
        let (goal, note) = db.query_row("SELECT goal,note FROM tasks WHERE id=?", [task], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        Ok((m, goal, note, prefs))
    })?;
    let (goal, note): (String, String) = (goal, note);
    let _lease = Lease::take([&path])?;
    let bin = store.read(|d| d.settings.bin_of(&m.agent));
    let task_id = new();
    let prompt=format!("只读检查当前仓库。不得写文件或执行提交。只返回可用 git apply 应用的统一文本补丁，以 diff --git 开头，使用 a/ 和 b/ 路径及正确的 hunk 行数。\n任务：{goal}\n交接：{note}\n偏好：{prefs}\n改动要求：{}",field(&instruction,2000)?);
    let raw = agent::oneshot::run(agent::oneshot::OneShot {
        task_id: &task_id,
        cwd: &path,
        agent: &m.agent,
        bin: &bin,
        model: m.model,
        prompt,
        what: "生成补丁",
    })
    .await?;
    let raw = raw.trim_start();
    let text = if let Some(fenced) = raw.strip_prefix("```diff") {
        fenced
            .trim_start()
            .trim_end_matches(['\r', '\n'])
            .strip_suffix("```")
            .unwrap_or(fenced)
    } else {
        raw
    };
    if !text.starts_with("diff --git ") {
        bail!("Agent 未返回可用的统一补丁，请调整目标或自行粘贴补丁")
    }
    Ok(text.trim_end_matches(['\r', '\n']).to_owned() + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn isolated_edit_stale_preview_and_local_push() -> Result<()> {
        let root = std::env::temp_dir().join(new());
        let src = root.join("repo");
        fs::create_dir_all(&src)?;
        git(&src, &["init", "-b", "main"])?;
        git(&src, &["config", "user.email", "test@example.invalid"])?;
        git(&src, &["config", "user.name", "test"])?;
        git(&src, &["config", "core.autocrlf", "false"])?;
        git(&src, &["config", "commit.gpgsign", "false"])?;
        fs::write(src.join("test_a.py"),"import unittest\nclass TestA(unittest.TestCase):\n    def test_a(self):\n        self.assertTrue(True)\n")?;
        fs::write(src.join(".gitignore"), "__pycache__/\n")?;
        git(&src, &["add", "test_a.py", ".gitignore"])?;
        fs::write(src.join("a.txt"), "one\n")?;
        git(&src, &["add", "a.txt"])?;
        git(&src, &["commit", "-m", "base"])?;
        let remote_path = proc::norm(root.join("remote.git"));
        git(&src, &["init", "--bare", &remote_path])?;
        git(&src, &["remote", "add", "origin", &remote_path])?;
        let store = Store::load(root.join("data"))?;
        let bot = Bot::open(&root.join("data"));
        store.write(|d| {
            d.repos.push(crate::store::Repo {
                id: "r".into(),
                path: proc::norm(&src),
                name: "R".into(),
                origin_url: None,
                added_at: 0,
                run_configs: vec![],
            });
            Ok(())
        })?;
        bot.with(|db| {
            prepare(
                db,
                &store,
                Command::Start {
                    scope: Scope::Repo("r".into()),
                    agent: "codex".into(),
                    goal: "check".into(),
                },
            )?;
            db.execute("UPDATE tasks SET state='done'", [])?;
            Ok(())
        })?;
        let token = |p: &str, a: Action| -> Result<String> {
            Ok(preview(&bot, &store, 1, p, a)?["token"]
                .as_str()
                .unwrap()
                .into())
        };
        let run = |p: &str, a: Action| execute(&bot, &store, &token(p, a)?);
        run(
            "",
            Action::Fork {
                source: proc::norm(&src),
            },
        )?;
        let path = bot.with(|db| {
            Ok(db.query_row("SELECT path FROM branches", [], |r| r.get::<_, String>(0))?)
        })?;
        let p = Path::new(&path);
        let ws = workspace::create(
            &store,
            workspace::CreateWorkspace {
                name: "w".into(),
                items: vec![workspace::ItemSpec {
                    repo_id: "r".into(),
                    branch: "".into(),
                    create_branch: false,
                    base: None,
                    existing: Some(proc::norm(&src)),
                    path: None,
                    work_dir: None,
                }],
            },
        )?;
        run(
            &path,
            Action::Attach {
                workspace: ws.id.clone(),
            },
        )?;
        run(&path, Action::Detach { workspace: ws.id })?;
        let patch =
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-one\n+two\n";
        let apply = || Action::Apply {
            patch: patch.into(),
        };
        assert!(token(&proc::norm(&src), apply()).is_err());
        let first = token(&path, apply())?;
        execute(&bot, &store, &first)?;
        assert!(execute(&bot, &store, &first).is_err());
        assert_eq!(fs::read_to_string(src.join("a.txt"))?, "one\n");
        assert_eq!(fs::read_to_string(p.join("a.txt"))?, "two\n");
        let commit = || Action::Commit {
            message: "second".into(),
        };
        let stale = token(&path, commit())?;
        fs::write(p.join("a.txt"), "external\n")?;
        assert!(execute(&bot, &store, &stale).is_err());
        fs::write(p.join("a.txt"), "two\n")?;
        assert!(execute(&bot, &store, &stale).is_err());
        assert!(token(
            &path,
            Action::Test {
                preset: "arbitrary".into()
            }
        )
        .is_err());
        let review_commit = || preview(&bot, &store, 1, &path, commit());
        assert!(review_commit()?["detail"]
            .as_str()
            .unwrap()
            .contains("待验证"));
        if proc::resolve(if cfg!(windows) { "python" } else { "python3" }).is_some() {
            run(
                &path,
                Action::Test {
                    preset: "python".into(),
                },
            )?;
            assert!(review_commit()?["detail"]
                .as_str()
                .unwrap()
                .contains("已通过"));
        }
        run(&path, commit())?;
        let push = token(&path, Action::Push)?;
        execute(&bot, &store, &push)?;
        let branch = git::current_branch(p).unwrap();
        assert_eq!(remote(p, &branch)?.2, rev(p, "HEAD")?);
        assert!(token(&path, Action::Push).is_err());
        drop(bot);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}

// Claim before touching the filesystem. A crash or partial failure must never
// replay worktree creation just because the IM retried the original event.
pub(crate) fn create_workspace(
    bot: &Bot,
    store: &Store,
    id: i64,
    input: workspace::CreateWorkspace,
) -> Result<crate::store::Workspace> {
    let paths = store.read(|d| {
        input
            .items
            .iter()
            .filter_map(|i| {
                d.repos
                    .iter()
                    .find(|r| r.id == i.repo_id)
                    .map(|r| r.path.clone())
            })
            .collect::<Vec<_>>()
    });
    let _lease = Lease::take(paths)?;
    bot.with(|db|{
        if db.execute("UPDATE workspace_requests SET state='running' WHERE request=? AND state='pending'
            AND EXISTS (SELECT 1 FROM requests r JOIN installs i ON i.id=r.channel WHERE r.id=request AND i.approved=1 AND r.at>?)",params![id,now_ms()-86_400_000])?!=1{
            bail!("请求已处理、过期或授权已变更，请核对工作区")
        }
        Ok(())
    })?;
    let result = workspace::create(store, input);
    bot.with(|db| {
        transact(db, |db| {
            let message = if result.is_ok() {
                "工作区已在桌面创建。请另行授权需要跟进的任务。"
            } else {
                "工作区未确认创建成功，请在桌面核对。"
            };
            db.execute(
                "INSERT INTO outbox SELECT ?,channel,NULL,?,?,'ready',0 FROM requests WHERE id=?",
                params![new(), message, now_ms(), id],
            )?;
            if result.is_ok() {
                db.execute("DELETE FROM requests WHERE id=?", [id])?;
            } else {
                db.execute(
                    "UPDATE workspace_requests SET state='review' WHERE request=?",
                    [id],
                )?;
            }
            Ok(())
        })
    })
    .map_err(|_| AppError::Msg("回执未保存，请先核对工作区，不要重复创建".into()))?;
    result
}
