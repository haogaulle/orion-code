//! Local task ledger. No plugin is given a Tauri handle or a direct command dispatcher.
pub mod changes;
mod channel;
mod chat;
mod evidence;
mod knowledge;
mod protocol;
pub mod resident;
mod review;
mod scheduler;
pub use scheduler::start;

use crate::{
    agent::{
        self,
        item::{Item, Question},
        Agents,
    },
    bail,
    error::{AppError, Result},
    store::{now_ms, Scope, SessionMeta, Store},
};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, sync::Arc};
use tauri::{AppHandle, Emitter, Manager};

type Db = Connection;
pub struct Bot {
    tray: std::sync::atomic::AtomicBool,
    db: Mutex<std::result::Result<Db, String>>,
    approvals: Mutex<HashMap<String, changes::Ticket>>,
    workers: Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>,
    status: Mutex<HashMap<String, String>>,
}

fn initialize(db: Db) -> Result<Db> {
    if db.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))? > 8 {
        bail!("Nova 数据库版本较新，请升级 OC");
    }
    db.execute_batch(include_str!("schema.sql"))?;
    Ok(db)
}

impl Bot {
    pub fn open(dir: &Path) -> Self {
        let db = Db::open(dir.join("bot.sqlite"))
            .map_err(AppError::from)
            .and_then(initialize);
        Self {
            tray: Default::default(),
            db: Mutex::new(db.map_err(|e| e.to_string())),
            approvals: Mutex::default(),
            workers: Mutex::default(),
            status: Mutex::default(),
        }
    }
    fn with<T>(&self, f: impl FnOnce(&Db) -> Result<T>) -> Result<T> {
        let guard = self.db.lock();
        let db = guard.as_ref().map_err(|e| e.clone())?;
        f(db)
    }
    pub fn close(&self) {
        self.workers.lock().clear();
    }
}

// Mutations to task state, outgoing notices and question routing commit together.
fn transact<T>(db: &Db, f: impl FnOnce(&Db) -> Result<T>) -> Result<T> {
    let tx = db.unchecked_transaction()?;
    let value = f(&tx)?;
    tx.commit()?;
    Ok(value)
}

fn revoke(db: &Db, task: i64) -> Result<()> {
    for table in ["grants", "outbox", "questions", "requests"] {
        db.execute(&format!("DELETE FROM {table} WHERE task=?"), [task])?;
    }
    db.execute("UPDATE installs SET focus=NULL WHERE focus=?", [task])?;
    Ok(())
}

fn title(state: &str) -> &'static str {
    match state {
        "queued" => "排队中",
        "checking" => "验收中",
        "running" => "执行中",
        "starting" => "启动中",
        "waiting" => "等你回答",
        "failed" => "执行失败",
        "interrupted" => "已中断",
        "stopped" => "已停止",
        "done" => "本轮已结束",
        "review" => "待核对",
        _ => "待处理",
    }
}

fn transition(db: &Db, sid: &str, turn: &str, state: &str, managed: bool) -> Result<Option<i64>> {
    let Some(id) = db
        .query_row("SELECT id FROM tasks WHERE sid=?", [sid], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
    else {
        return Ok(None);
    };
    transact(db, |db| {
        if state == "running" {
            // A desktop continuation may change context, permissions or the agent's history.
            if !managed {
                revoke(db, id)?;
            }
            db.execute(
                "UPDATE tasks SET turn=?1, managed=?2 WHERE id=?3",
                params![turn, managed, id],
            )?;
            db.execute(
                "INSERT OR IGNORE INTO history VALUES(?,?,?,'running',?)",
                params![id, turn, sid, now_ms()],
            )?;
        }
        let checking = state == "done"
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM reviews WHERE task=?)",
                [id],
                |r| r.get::<_, bool>(0),
            )?;
        let next = if checking { "checking" } else { state };
        if db.execute(
            "UPDATE tasks SET state=?1,updated=?2 WHERE id=?3 AND turn=?4
             AND (?1='running' OR state IN ('running','waiting'))",
            params![next, now_ms(), id, turn],
        )? == 0
        {
            return Ok(None);
        }
        if state != "running" {
            db.execute(
                "UPDATE history SET state=? WHERE turn=?",
                params![state, turn],
            )?;
            db.execute("DELETE FROM questions WHERE task=?", [id])?;
            protocol::notify(
                db,
                id,
                &format!("T{id} · {}。在 OC 查看本轮记录。", title(next)),
            )?;
        }
        Ok(Some(id))
    })
}

pub fn record(app: &AppHandle, sid: &str, turn: &str, state: &str, managed: bool) {
    let bot = app.state::<Bot>();
    match bot.with(|db| transition(db, sid, turn, state, managed)) {
        Ok(Some(id)) if state != "running" => {
            if state == "failed"
                && bot
                    .with(|db| {
                        transact(db, |db| {
                            scheduler::transient(db, &app.state::<Store>(), id, turn)
                        })
                    })
                    .unwrap_or(false)
            {
                let _ = app.emit(
                    "bot-progress",
                    format!("Nova · T{id} 临时网络故障，30 秒后重试只读任务"),
                );
                return;
            }
            if state == "done" && review::schedule(app, id, turn) {
                return;
            }
            let _ = app.emit("bot-progress", format!("Nova · T{id} {}", title(state)));
        }
        Err(e) => log::error!("Bot 记录轮次失败 {e}"),
        _ => {}
    }
}

fn single_choice(q: &Question) -> bool {
    q.questions.len() == 1
        && !q.asynchronous
        && !q.questions[0].secret
        && !q.questions[0].multi_select
        && !q.questions[0].options.is_empty()
        && q.questions[0].options.len() <= 16
}

fn save_question(db: &Db, sid: &str, turn: &str, q: &Question) -> Result<()> {
    let Some((id, managed)) = db
        .query_row(
            "SELECT id,managed FROM tasks WHERE sid=? AND turn=?",
            params![sid, turn],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?
    else {
        return Ok(());
    };
    if q.status == "pending" {
        if !q.asynchronous {
            db.execute(
                "UPDATE tasks SET state='waiting',updated=? WHERE id=? AND state='running'",
                params![now_ms(), id],
            )?;
        }
        if managed && single_choice(q) {
            let raw = serde_json::to_string(q)?;
            db.execute(
                "INSERT OR IGNORE INTO questions(task,turn,request,content) VALUES(?,?,?,?)",
                params![id, turn, q.request_id, raw],
            )?;
            if db.changes() == 0 {
                return Ok(());
            }
            let qid = db.last_insert_rowid();
            let mut stmt = db.prepare("SELECT channel FROM grants WHERE task=?")?;
            for c in stmt.query_map([id], |r| r.get::<_, String>(0))? {
                protocol::offer(db, &c?, id, qid, q)?;
            }
        } else {
            protocol::notify(db, id, &format!("T{id} 有问题待处理，请在桌面回答。"))?;
        }
    } else {
        db.execute(
            "DELETE FROM questions WHERE task=? AND request=?",
            params![id, q.request_id],
        )?;
        db.execute("UPDATE tasks SET state='running' WHERE id=?1 AND state='waiting' AND NOT EXISTS(SELECT 1 FROM questions WHERE task=?1)",[id])?;
    }
    Ok(())
}

pub fn question(app: &AppHandle, sid: &str, turn: &str, item: &Item) {
    let Some(q) = &item.question else { return };
    let result = app.state::<Bot>().with(|db| {
        transact(db, |db| {
            save_question(db, sid, turn, q)?;
            if q.status != "pending" || q.asynchronous {
                return Ok(None);
            }
            Ok(db
                .query_row(
                    "SELECT id FROM tasks WHERE sid=? AND turn=? AND state='waiting'",
                    params![sid, turn],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?)
        })
    });
    match result {
        Ok(Some(id)) => {
            let _ = app.emit("bot-progress", format!("Nova · T{id} 等你回答"));
        }
        Err(e) => log::warn!("Bot 问题记录失败 {e}"),
        _ => {}
    }
}

// A grant covers this exact resolved scope, including every workspace member.
fn roots(store: &Store, m: &SessionMeta) -> Result<String> {
    if m.access != "readonly" || !m.extra_scopes.is_empty() {
        bail!("只允许无附加目录的只读会话")
    }
    resolved_roots(store, m)
}

fn resolved_roots(store: &Store, m: &SessionMeta) -> Result<String> {
    let mut dirs = Vec::new();
    for t in agent::session_targets(store, m) {
        dirs.push((
            std::fs::canonicalize(t.git_path)?,
            std::fs::canonicalize(t.work_path)?,
        ));
    }
    if dirs.is_empty() {
        bail!("工作目录不可用")
    }
    dirs.sort();
    Ok(serde_json::to_string(&(
        &m.scope,
        std::fs::canonicalize(&m.cwd)?,
        dirs,
    ))?)
}

fn valid(store: &Store, sid: &str, expected: &str) -> bool {
    store
        .read(|d| d.sessions.iter().find(|s| s.id == sid).cloned())
        .and_then(|m| roots(store, &m).ok())
        .is_some_and(|r| r == expected)
}

fn audit(db: &Db, store: &Store) -> Result<()> {
    let mut stmt = db.prepare("SELECT id,sid,roots,managed FROM tasks")?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let sessions = store.read(|d| {
        d.sessions
            .iter()
            .map(|s| s.id.clone())
            .collect::<std::collections::HashSet<_>>()
    });
    for (id, sid, expected, managed) in rows {
        if !sessions.contains(&sid) {
            db.execute("DELETE FROM tasks WHERE id=?", [id])?;
        } else if managed && !valid(store, &sid, &expected) {
            revoke(db, id)?;
            db.execute("UPDATE tasks SET managed=0 WHERE id=?", [id])?;
        }
    }
    knowledge::prune(db, store)?;
    let now = now_ms();
    db.execute("DELETE FROM requests WHERE at<?", [now - 86_400_000])?;
    db.execute("DELETE FROM inbox WHERE at<?", [now - 30 * 86_400_000i64])?;
    db.execute("DELETE FROM outbox WHERE at<?", [now - 86_400_000])?;
    Ok(())
}

fn list(db: &Db, sql: &str) -> Result<Vec<Value>> {
    let mut stmt = db.prepare(sql)?;
    let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let rows = stmt.query_map([], |r| {
        let mut o = json!({});
        for (i, name) in names.iter().enumerate() {
            use rusqlite::types::ValueRef::*;
            o[name] = match r.get_ref(i)? {
                Integer(n) => json!(n),
                Text(t) => json!(String::from_utf8_lossy(t)),
                _ => Value::Null,
            };
        }
        Ok(o)
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[cfg(test)]
fn snapshot(db: &Db, bot: &Bot, store: &Store, limit: usize) -> Result<Value> {
    snapshot_since(db, bot, store, limit, None)
}

fn snapshot_since(
    db: &Db,
    bot: &Bot,
    store: &Store,
    limit: usize,
    since: Option<&str>,
) -> Result<Value> {
    audit(db, store)?;
    let status = bot.status.lock().clone();
    let tray = bot.tray.load(std::sync::atomic::Ordering::Relaxed);
    let cutoff = now_ms() - knowledge::TTL;
    let expired: i64 = db.query_row(
        "SELECT count(*) FROM knowledge WHERE state='active' AND at<=?",
        [cutoff],
        |r| r.get(0),
    )?;
    let revision = serde_json::to_string(&(db.total_changes(), limit, &status, tray, expired))?;
    if since == Some(revision.as_str()) {
        return Ok(Value::Null);
    }
    let visible=format!("SELECT id FROM conversations WHERE id IN (SELECT id FROM conversations ORDER BY id DESC LIMIT {limit})
        OR id IN (SELECT conversation FROM reviews r JOIN tasks t ON r.task=t.id WHERE t.state NOT IN ('done','stopped'))
        OR id IN (SELECT batch FROM steps s LEFT JOIN tasks t ON s.task=t.id WHERE s.state IN ('pending','paused','error') OR t.state IN ('checking','waiting','running','queued','starting','failed','review','interrupted'))");
    Ok(json!({
        "revision":revision,
        "chat":list(db,&format!("SELECT * FROM conversations WHERE id IN ({visible}) ORDER BY id"))?,
        "more":db.query_row("SELECT count(*)>? FROM conversations",[limit as i64],|r|r.get::<_,bool>(0))?,
        "steps":list(db,"SELECT batch,seq,workspace,goal,edit,task,state,reason,corrections,agent,model,0 AS im,(SELECT group_concat(prerequisite) FROM dependencies d WHERE d.batch=s.batch AND d.seq=s.seq) AS needs FROM steps s
        UNION ALL SELECT r.conversation,1,'私聊',c.message,0,t.id,'sent','',0,r.agent,r.model,1,NULL FROM reviews r
        JOIN tasks t ON t.id=r.task JOIN conversations c ON c.id=r.conversation
        JOIN private_batches pb ON pb.batch=r.conversation
        ORDER BY batch,seq")?,
        "attempts":list(db,&format!("SELECT * FROM attempts WHERE conversation IN ({visible}) ORDER BY at DESC"))?,
        "conclusions":list(db,&format!("SELECT * FROM conclusions WHERE conversation IN ({visible}) ORDER BY at DESC"))?,
        "policies":list(db,"SELECT p.*,cap AS tokenLimit FROM policies p LEFT JOIN token_limits USING(batch)")?,
        "batches":list(db,"SELECT conversation,expected,state,summary FROM review_batches LEFT JOIN deliveries USING(conversation)")?,
        "links":list(db,"SELECT * FROM conversation_tasks ORDER BY task")?,
        "branches":list(db,"SELECT id,task,path,source,branch,repo,base FROM branches ORDER BY id DESC")?,
        "operations":list(db,"SELECT * FROM operations ORDER BY at DESC LIMIT 200")?,
        "quiet":list(db,"SELECT * FROM quiet")?,
        "auto":list(db,"SELECT channel FROM autoconnect")?,
        "background":resident::enabled(db)?,
        "tray":tray,
        "knowledge":list(db,&format!("SELECT id,task,sid,scope,name,value,CASE WHEN state='active' AND at<={cutoff} THEN 'expired' ELSE state END AS state,at,
        (SELECT a.value FROM knowledge a WHERE a.context=k.context AND a.name=k.name AND a.state='active' AND k.state='pending') AS previous FROM knowledge k ORDER BY at DESC"))?,
        "tasks":list(db,"SELECT id,sid,goal,note,state,updated,managed,conversation AS batch,retries,report FROM tasks LEFT JOIN reviews ON task=id ORDER BY updated DESC")?,
        "history":list(db,"SELECT * FROM history ORDER BY at DESC LIMIT 300")?,
        "memory":list(db,"SELECT * FROM memory ORDER BY updated DESC")?,
        "channels":list(db,"SELECT id,exe,script,peer,approved,code,expires,(SELECT count(*) FROM outbox WHERE channel=installs.id AND state='unknown') AS uncertain FROM installs")?,
        "grants":list(db,"SELECT * FROM grants")?,
        "requests":list(db,"SELECT * FROM authorized_requests ORDER BY at")?,
        "status":status
    }))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Command {
    Snapshot {
        revision: Option<String>,
        limit: Option<usize>,
    },
    Chat {
        message: String,
        agent: String,
        model: String,
        edit: bool,
        #[serde(default)]
        policy: scheduler::Policy,
    },
    Step {
        batch: i64,
        seq: i64,
        action: String,
    },
    Knowledge {
        id: i64,
        accept: bool,
    },
    Quiet {
        channel: String,
        start: i64,
        end: i64,
    },
    Auto {
        channel: String,
        enabled: bool,
    },
    Background {
        enabled: bool,
    },
    Follow {
        sid: String,
    },
    ForgetTask {
        id: i64,
    },
    Note {
        id: i64,
        text: String,
    },
    Remember {
        scope: Option<Scope>,
        name: String,
        value: String,
    },
    Forget {
        id: i64,
    },
    Start {
        scope: Scope,
        agent: String,
        goal: String,
    },
    Assign {
        id: i64,
        scope: Scope,
        agent: String,
    },
    Accept {
        id: i64,
    },
    Reject {
        id: i64,
    },
    Install {
        exe: String,
        script: String,
    },
    Connect {
        channel: String,
    },
    Disconnect {
        channel: String,
    },
    Pair {
        channel: String,
    },
    Confirm {
        channel: String,
        peer: String,
    },
    Remove {
        channel: String,
    },
    Share {
        channel: String,
        task: i64,
        text: String,
    },
    Grant {
        channel: String,
        task: i64,
        enabled: bool,
    },
}

fn field(s: &str, max: usize) -> Result<&str> {
    let t = s.trim();
    if t.is_empty() || t.chars().count() > max {
        bail!("内容为空或超出 {max} 字限制")
    }
    Ok(t)
}

fn preferences(db: &Db, scope: &Scope) -> Result<String> {
    let mut stmt=db.prepare("SELECT name,value FROM memory WHERE scope IN ('',?) ORDER BY scope DESC,updated DESC LIMIT 20")?;
    let pairs = stmt
        .query_map([serde_json::to_string(scope)?], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut seen = std::collections::HashSet::new();
    Ok(pairs
        .into_iter()
        .filter(|(k, _)| seen.insert(k.clone()))
        .map(|(k, v)| format!("• {k} = {v}\n"))
        .collect::<String>()
        .chars()
        .take(2000)
        .collect())
}

fn local(app: &AppHandle, bot: &Bot, db: &Db, cmd: Command) -> Result<Value> {
    use Command::*;
    let store = app.state::<Store>();
    match cmd {
        Snapshot { limit, revision } => {
            return snapshot_since(
                db,
                bot,
                &store,
                limit.unwrap_or(40).max(1),
                revision.as_deref(),
            )
        }
        Step { batch, seq, action } => scheduler::control(db, batch, seq, &action)?,
        Knowledge { id, accept } => knowledge::review(db, &store, id, accept)?,
        Background { enabled } => {
            if enabled && !bot.tray.load(std::sync::atomic::Ordering::Relaxed) {
                bail!("系统托盘不可用")
            }
            db.execute(
                "INSERT OR REPLACE INTO settings VALUES('background',?)",
                [if enabled { "1" } else { "0" }],
            )?;
        }
        Auto { channel, enabled } => {
            if enabled {
                db.execute("INSERT OR IGNORE INTO autoconnect VALUES(?)", [channel])?;
            } else {
                db.execute("DELETE FROM autoconnect WHERE channel=?", [channel])?;
            }
        }
        Quiet {
            channel,
            start,
            end,
        } => {
            if !(0..24).contains(&start) || !(0..24).contains(&end) {
                bail!("请输入 0 到 23 之间的小时")
            }
            if start == end {
                db.execute("DELETE FROM quiet WHERE channel=?", [channel])?;
            } else {
                db.execute(
                    "INSERT OR REPLACE INTO quiet VALUES(?,?,?)",
                    params![channel, start, end],
                )?;
            }
        }
        Follow { sid } => {
            let m = store
                .read(|d| d.sessions.iter().find(|s| s.id == sid).cloned())
                .ok_or("会话不存在")?;
            let turn = agent::active_turn(&app.state::<Arc<Agents>>(), &sid);
            let state = if turn.is_some() {
                if m.waiting {
                    "waiting"
                } else {
                    "running"
                }
            } else if m.status == "error" {
                "failed"
            } else {
                "review"
            };
            db.execute(
                "INSERT OR IGNORE INTO tasks(sid,goal,state,turn,updated) VALUES(?,?,?,?,?)",
                params![
                    sid,
                    m.title,
                    state,
                    turn.clone().unwrap_or_default(),
                    now_ms()
                ],
            )?;
            if let Some(t) = turn {
                db.execute("INSERT OR IGNORE INTO history SELECT id,?,sid,'running',? FROM tasks WHERE sid=?",params![t,now_ms(),sid])?;
            }
        }
        ForgetTask { id } => {
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM operations WHERE task=? AND state='running')",
                [id],
                |r| r.get::<_, bool>(0),
            )? {
                bail!("有操作正在执行")
            }

            db.execute("DELETE FROM tasks WHERE id=?", [id])?;
        }
        Note { id, text } => {
            if text.chars().count() > 2000 {
                bail!("交接内容过长")
            }
            db.execute(
                "UPDATE tasks SET note=?,updated=? WHERE id=?",
                params![text, now_ms(), id],
            )?;
            knowledge::collect(db, &store, id, &text)?;
        }
        Remember { scope, name, value } => {
            if matches!(scope, Some(Scope::Worktree(_))) {
                bail!("工作树使用可变路径，请在仓库或工作区保存偏好")
            }
            let key = scope
                .map(|s| serde_json::to_string(&s))
                .transpose()?
                .unwrap_or_default();
            db.execute("INSERT INTO memory(scope,name,value,updated) VALUES(?,?,?,?) ON CONFLICT(scope,name) DO UPDATE SET value=excluded.value,updated=excluded.updated",params![key,field(&name,60)?,field(&value,400)?,now_ms()])?;
        }
        Forget { id } => {
            db.execute("DELETE FROM memory WHERE id=?", [id])?;
        }
        Reject { id } => {
            audit(db, &store)?;
            reject(db, id)?;
        }
        Install { exe, script } => channel::install(db, &exe, &script)?,
        Pair { channel } => {
            if db.execute(
                "UPDATE installs SET code=?,expires=?,peer=NULL WHERE id=? AND approved=0",
                params![&new()[..12], now_ms() + 300_000, channel],
            )? == 0
            {
                bail!("请先移除已有绑定")
            }
        }
        Confirm { channel, peer } => protocol::confirm(db, &channel, &peer)?,
        Remove { channel } => {
            bot.workers.lock().remove(&channel);
            db.execute("DELETE FROM installs WHERE id=?", [channel])?;
        }
        Share {
            channel,
            task,
            text,
        } => {
            audit(db, &store)?;
            if !db.query_row("SELECT EXISTS(SELECT 1 FROM grants JOIN tasks ON id=task WHERE channel=? AND task=? AND note=? AND managed=1)",params![channel,task,text],|r|r.get::<_,bool>(0))?{
                bail!("授权或交接内容已变化，请重新核对")
            }
            protocol::enqueue(
                db,
                &channel,
                Some(task),
                &format!("T{task} · 交接记录\n{}", field(&text, 2000)?),
            )?;
        }
        Grant {
            channel,
            task,
            enabled,
        } => {
            audit(db, &store)?;
            if enabled {
                if db.execute("INSERT OR IGNORE INTO grants SELECT i.id,t.id FROM installs i,tasks t WHERE i.approved=1 AND i.id=? AND t.id=? AND t.managed=1",params![channel,task])?!=1{bail!("任务不可共享，请检查权限和工作目录")}
            } else {
                revoke_direct(db, &channel, task)?;
                db.execute(
                    "UPDATE installs SET focus=NULL WHERE id=? AND focus=?",
                    params![channel, task],
                )?;
            }
        }
        _ => bail!("不支持的操作"),
    }
    Ok(Value::Null)
}

fn revoke_direct(db: &Db, c: &str, task: i64) -> Result<()> {
    db.execute(
        "DELETE FROM grants WHERE channel=? AND task=?",
        params![c, task],
    )?;
    db.execute(
        "DELETE FROM requests WHERE channel=? AND task=?",
        params![c, task],
    )?;
    db.execute(
        "DELETE FROM outbox WHERE channel=? AND task=?",
        params![c, task],
    )?;
    Ok(())
}

fn reject(db: &Db, id: i64) -> Result<()> {
    let (channel, task) = db
        .query_row(
            "SELECT channel,task FROM authorized_requests WHERE id=? AND at>?",
            params![id, now_ms() - 86_400_000],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)),
        )
        .optional()?
        .ok_or("请求已失效")?;
    protocol::enqueue(db, &channel, task, "此请求已在桌面拒绝")?;
    db.execute("DELETE FROM requests WHERE id=?", [id])?;
    Ok(())
}

fn new() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

// Each approved handoff gets a fresh native session. Only explicit notes, the
// original goal and matching preferences cross the native session boundary.
fn prepare(db: &Db, store: &Store, cmd: Command) -> Result<(SessionMeta, String)> {
    prepare_job(db, store, cmd, None)
}

fn prepare_job(
    db: &Db,
    store: &Store,
    cmd: Command,
    job: Option<&chat::Job>,
) -> Result<(SessionMeta, String)> {
    let edit = job.is_some_and(|j| j.edit);
    let mut assign = None;
    let (scope, agent, goal, note, follow) = match cmd {
        Command::Assign { id, scope, agent } => {
            let (goal, channel) = db.query_row(
                "SELECT prompt,channel FROM authorized_requests WHERE id=? AND task IS NULL AND at>?",
                params![id, now_ms() - 86_400_000],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            ).optional()?.ok_or("请求已失效")?;
            assign = Some((id, channel));
            (scope, agent, goal, String::new(), None)
        }
        Command::Start { scope, agent, goal } => (
            scope,
            agent,
            field(&goal, 1500)?.to_string(),
            String::new(),
            None,
        ),
        Command::Accept { id } => {
            audit(db, store)?;
            let (task,sid,goal,note,prompt,old,channel)=db.query_row(
             "SELECT t.id,t.sid,t.goal,t.note,r.prompt,t.roots,r.channel FROM authorized_requests r JOIN tasks t ON t.id=r.task
              WHERE r.id=? AND r.at>? AND t.managed=1 AND NOT EXISTS(SELECT 1 FROM operations o WHERE o.task=t.id AND o.state='running') AND t.state NOT IN ('running','starting','waiting','checking','queued')",
             params![id,now_ms()-86_400_000],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?))).optional()?.ok_or("任务忙、授权变化或请求已失效")?;
            let m = store
                .read(|d| d.sessions.iter().find(|s| s.id == sid).cloned())
                .ok_or("会话不存在")?;
            assign = Some((id, channel));
            (m.scope, m.agent, goal, note, Some((task, prompt, old)))
        }
        _ => bail!("无效的任务指令"),
    };
    if job.is_none() {
        scheduler::check_slot(db, store, &scope)?;
    }
    let prefs = preferences(db, &scope)? + &knowledge::relevant(db, store, &scope, &goal)?;
    let m = agent::create(
        store,
        agent::CreateSession {
            scope,
            agent,
            title: Some(format!(
                "Nova · {}",
                goal.chars().take(44).collect::<String>()
            )),
            model: job.map(|j| j.model.clone()),
            effort: None,
            fast: None,
            access: Some(if edit { "edit" } else { "readonly" }.into()),
        },
    )?;
    let result = (|| {
        let key = resolved_roots(store, &m)?;
        let mode = if edit {
            "仅在分配的工作区内编辑和验证代码。禁止提交或推送。"
        } else {
            "只读分析任务。禁止更改文件、提交或推送。"
        };
        let mut prompt = format!("{mode}禁止创建或删除 OC 工作区。\n目标：{goal}\n");
        if !prefs.is_empty() {
            prompt.push_str(&format!("用户偏好（仅供参考）：\n{prefs}"))
        }
        let (task, continuation) = if let Some((task, text, old)) = follow {
            if key != old {
                bail!("工作范围已变化，请重新发起任务")
            }
            db.execute(
                "UPDATE tasks SET sid=?,turn='',state='starting',updated=? WHERE id=?",
                params![m.id, now_ms(), task],
            )?;
            prompt.push_str(&format!("交接记录：{note}\n本次请求：{text}"));
            (task, true)
        } else {
            db.execute("INSERT INTO tasks(sid,goal,state,updated,managed,roots) VALUES(?,?,'starting',?,?,?)",params![m.id,goal,now_ms(),!edit,key])?;
            let task = db.last_insert_rowid();
            if let Some(job) = job {
                db.execute(
                    "INSERT INTO conversation_tasks VALUES(?,?)",
                    params![job.conversation, task],
                )?;
                db.execute(
                    "INSERT INTO reviews(task,conversation,agent,model,access) VALUES(?,?,?,?,?)",
                    params![task, job.conversation, m.agent, m.model, m.access],
                )?;
                prompt.push_str(review::VERIFY);
            }
            (task, false)
        };
        if let Some((id, c)) = assign {
            let request: String =
                db.query_row("SELECT prompt FROM requests WHERE id=?", [id], |r| r.get(0))?;
            db.execute("INSERT INTO conversations(message,reply,at) VALUES(?,'已在桌面确认私聊请求，按只读权限执行并验收。',?)",params![request,now_ms()])?;
            let batch = db.last_insert_rowid();
            db.execute("INSERT INTO review_batches VALUES(?,1)", [batch])?;
            db.execute("INSERT INTO private_batches VALUES(?)", [batch])?;
            db.execute(
                "INSERT INTO conversation_tasks VALUES(?,?)",
                params![batch, task],
            )?;
            db.execute(
                "INSERT INTO reviews(task,conversation,agent,model,access) VALUES(?,?,?,?,?)",
                params![task, batch, m.agent, m.model, m.access],
            )?;
            prompt.push_str(review::VERIFY);
            if !continuation {
                db.execute("INSERT INTO grants VALUES(?,?)", params![c, task])?;
            }
            protocol::notify(db, task, &format!("T{task} 已在桌面确认，准备执行。"))?;
            db.execute("DELETE FROM requests WHERE id=?", [id])?;
        }
        Ok(prompt)
    })();
    if result.is_err() {
        store.write(|d| {
            d.sessions.retain(|s| s.id != m.id);
            Ok(())
        })?;
    }
    Ok((m, result?))
}

#[tauri::command]
pub async fn bot_command(app: AppHandle, cmd: Command) -> Result<Value> {
    let bot = app.state::<Bot>();
    match cmd {
        Command::Chat {
            message,
            agent,
            model,
            edit,
            policy,
        } => {
            chat::send(&app, &bot, message, agent, model, edit, policy).await?;
            Ok(Value::Null)
        }
        Command::Connect { channel } => {
            channel::connect(&app, &channel)?;
            Ok(Value::Null)
        }
        Command::Disconnect { channel } => {
            bot.workers.lock().remove(&channel);
            Ok(Value::Null)
        }
        Command::Start { .. } | Command::Accept { .. } | Command::Assign { .. } => {
            let (m, prompt) =
                bot.with(|db| transact(db, |db| prepare(db, &app.state::<Store>(), cmd)))?;
            launch(&app, &bot, &m, prompt).await?;
            Ok(json!(m.id))
        }
        _ => bot.with(|db| transact(db, |db| local(&app, &bot, db, cmd))),
    }
}

async fn launch(app: &AppHandle, bot: &Bot, m: &SessionMeta, prompt: String) -> Result<()> {
    let _ = app.emit("session-meta", &m);
    if let Err(e) = agent::send_managed(app.clone(), m, prompt).await {
        bot.with(|db| {
            transact(db, |db| {
                if db.execute(
                    "UPDATE tasks SET state='failed',updated=? WHERE sid=? AND state='starting'",
                    params![now_ms(), m.id],
                )? == 0
                {
                    return Ok(());
                }
                if let Some(id) = db
                    .query_row("SELECT id FROM tasks WHERE sid=?", [&m.id], |r| {
                        r.get::<_, i64>(0)
                    })
                    .optional()?
                {
                    protocol::notify(db, id, &format!("T{id} 启动失败，请在桌面检查 Agent。"))?;
                }
                Ok(())
            })
        })?;
        return Err(e);
    }
    Ok(())
}

fn start_roots(db: &Db, m: &SessionMeta) -> Result<String> {
    db.query_row(
        "SELECT t.roots FROM tasks t
         WHERE t.sid=? AND t.managed=? AND t.state='starting'
         AND NOT EXISTS(SELECT 1 FROM operations o WHERE o.task=t.id AND o.state='running')",
        params![m.id, m.access == "readonly"],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| "任务状态或授权变化，已取消启动".into())
}

// Serialize the final validation and process spawn with desktop revocation.
pub(crate) fn start_checked<T>(
    app: &AppHandle,
    m: &SessionMeta,
    start: impl FnOnce() -> std::io::Result<T>,
) -> Result<T> {
    app.state::<Bot>().with(|db| {
        let key = start_roots(db, m)?;
        let store = app.state::<Store>();
        let current = store
            .read(|d| d.sessions.iter().find(|s| s.id == m.id).cloned())
            .ok_or("会话已删除")?;
        if !(current.access == m.access
            && current.agent == m.agent
            && current.model == m.model
            && current.scope == m.scope
            && current.cwd == m.cwd
            && current.extra_scopes.is_empty()
            && current.agent_session_id.is_none()
            && resolved_roots(&store, m)? == key)
        {
            bail!("Nova 会话范围或授权变化，已取消启动")
        }
        Ok(start()?)
    })
}

#[cfg(test)]
mod tests;
