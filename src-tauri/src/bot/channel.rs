//! Version 1 text transport. Only explicitly started local adapters are trusted.
use super::*;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    time::timeout,
};

const LIMIT: u64 = 128 * 1024;

pub(super) fn install(db: &Db, exe: &str, script: &str) -> Result<()> {
    for file in [exe, script].into_iter().filter(|s| !s.is_empty()) {
        if !Path::new(file).is_absolute() || !Path::new(file).is_file() {
            bail!("请使用已存在的绝对路径")
        }
    }
    field(exe, 4096)?;
    db.execute(
        "INSERT INTO installs(id,exe,script) VALUES(?,?,?)",
        params![new(), exe, script],
    )?;
    Ok(())
}

pub(super) fn connect(app: &AppHandle, id: &str) -> Result<()> {
    let bot = app.state::<Bot>();
    let (exe, script) = bot.with(|db| {
        Ok(
            db.query_row("SELECT exe,script FROM installs WHERE id=?", [id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?,
        )
    })?;
    let mut workers = bot.workers.lock();
    if workers.contains_key(id) {
        bail!("插件已在运行")
    }
    bot.group_control.lock().remove(id);
    let mut cmd = crate::proc::tokio_command(&exe);
    cmd.env_clear();
    for key in [
        "PATH",
        "HOME",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
        "XDG_DATA_HOME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "LANG",
        "SYSTEMROOT",
        "TEMP",
        "TMP",
    ] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    if !script.is_empty() {
        cmd.arg(&script);
    }
    cmd.env("OC_INSTALLATION_ID", id)
        .env("PYTHONUTF8", "1")
        .current_dir(
            Path::new(if script.is_empty() { &exe } else { &script })
                .parent()
                .ok_or("无效路径")?,
        );
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let input = child.stdin.take().ok_or("无法写入插件")?;
    let output = child.stdout.take().ok_or("无法读取插件")?;
    let (stop, mut stopped) = tokio::sync::oneshot::channel();
    workers.insert(id.into(), stop);
    bot.status.lock().insert(id.into(), "正在连接".into());
    let app = app.clone();
    let id = id.to_string();
    tauri::async_runtime::spawn(async move {
        let result = tokio::select! {
            _=&mut stopped=>Ok(()),
            r=serve(&app,&id,input,output)=>r
        };
        drop(stopped);
        let _ = child.kill().await;
        let bot = app.state::<Bot>();
        let mut workers = bot.workers.lock();
        if workers.get(&id).is_none_or(|tx| tx.is_closed()) {
            workers.remove(&id);
            bot.group_control.lock().remove(&id);
            bot.status.lock().insert(
                id.clone(),
                match result {
                    Ok(()) => "已断开".into(),
                    Err(e) => format!("连接中断 · {e}"),
                },
            );
        }
        drop(workers);
    });
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Frame {
    v: u32,
    id: String,
    installation_id: String,
    #[serde(rename = "type")]
    kind: String,
    body: Value,
}

async fn read(reader: &mut BufReader<ChildStdout>, channel: &str) -> Result<Frame> {
    let mut buf = Vec::new();
    reader.take(LIMIT + 1).read_until(b'\n', &mut buf).await?;
    if buf.is_empty() {
        bail!("插件已退出，请检查配置")
    }
    if buf.len() > LIMIT as usize || buf.last() != Some(&b'\n') {
        bail!("消息帧过长或不完整")
    }
    let f: Frame = serde_json::from_slice(&buf).map_err(|_| "插件消息格式错误")?;
    field(&f.id, 256)?;
    if f.installation_id != channel || f.v != 1 {
        bail!("插件实例或协议版本不匹配")
    }
    Ok(f)
}

fn frame(channel: &str, kind: &str, id: &str, body: Value) -> Value {
    json!({"v":1,"type":kind,"id":id,"installationId":channel,"body":body})
}

async fn write(writer: &mut ChildStdin, msg: Value) -> Result<()> {
    let mut s = serde_json::to_vec(&msg)?;
    s.push(b'\n');
    timeout(Duration::from_secs(10), writer.write_all(&s))
        .await
        .map_err(|_| "插件写入超时")??;
    Ok(())
}

pub(super) fn receipt(db: &Db, c: &str, kind: &str, body: &Value) -> Result<()> {
    let target = body["forId"].as_str().ok_or("缺少回执标识")?;
    if kind == "delivery.ok" {
        let message = body["messageId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("无效的平台消息编号")?;
        db.execute(
            "UPDATE buttons SET message=? WHERE delivery=? AND channel=? AND message IS NULL",
            params![message, target, c],
        )?;
        db.execute(
            "DELETE FROM outbox WHERE id=? AND channel=? AND state IN ('sending','unknown')",
            params![target, c],
        )?;
    } else {
        let retry = matches!(
            body["code"].as_str(),
            Some("busy" | "rate_limited" | "unavailable")
        );
        let delay = body["retryAfterMs"]
            .as_i64()
            .unwrap_or(5000)
            .clamp(1000, 86_400_000);
        db.execute("UPDATE outbox SET state=CASE WHEN ? AND attempt<4 THEN 'ready' ELSE 'unknown' END,at=? WHERE id=? AND channel=? AND state='sending'",params![retry,now_ms()+delay,target,c])?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Groups {
    Off,
    Query,
    Control,
}

fn negotiate(b: &Value) -> (bool, Groups, Vec<&'static str>) {
    let supports = |name: &str| {
        b["features"]
            .as_array()
            .is_some_and(|fs| fs.iter().any(|v| v == name))
    };
    let actions = supports("actions");
    let mut features = if actions { vec!["actions"] } else { vec![] };
    let mut groups = Groups::Off;
    if supports("groups") {
        features.push("groups");
        groups = Groups::Query;
        if supports("group_control") {
            features.push("group_control");
            groups = Groups::Control;
        }
    }
    (actions, groups, features)
}

fn diagnostic(body: &Value) -> &'static str {
    match body["code"].as_str() {
        Some("host_missing_group_control") => "宿主不支持群指令，请检查版本及能力协商",
        Some("not_configured") => "插件未配置",
        Some("login_expired") => "插件登录失效",
        _ => "插件报告未知错误",
    }
}

fn dispatch(
    db: &Db,
    agents: &Agents,
    store: &Store,
    c: &str,
    f: Frame,
    actions: bool,
    groups: Groups,
) -> Result<Option<Value>> {
    let status = match f.kind.as_str() {
        "message.received" => {
            audit(db, store)?;
            if let Ok(m) = serde_json::from_value(f.body) {
                protocol::receive(db, agents, c, &f.id, m, groups == Groups::Control)?
            } else {
                "invalid_event"
            }
        }
        "interaction.received" if actions => {
            audit(db, store)?;
            if let Ok(tap) = serde_json::from_value(f.body) {
                protocol::interaction(db, agents, c, &f.id, tap)?
            } else {
                "invalid_event"
            }
        }
        "delivery.ok" | "event.error" => {
            receipt(db, c, &f.kind, &f.body)?;
            return Ok(None);
        }
        _ => "unsupported_feature",
    };
    Ok(Some(if matches!(status, "accepted" | "duplicate") {
        frame(
            c,
            "event.ack",
            &new(),
            json!({"forId":f.id,"status":status}),
        )
    } else {
        frame(
            c,
            "event.error",
            &new(),
            json!({"forId":f.id,"code":status}),
        )
    }))
}

fn handle(
    app: &AppHandle,
    c: &str,
    f: Frame,
    actions: bool,
    groups: Groups,
) -> Result<Option<Value>> {
    if groups == Groups::Off && f.body["route"]["chatType"] == "group" {
        return Ok(Some(frame(
            c,
            "event.error",
            &new(),
            json!({"forId":f.id,"code":"unsupported_feature"}),
        )));
    }
    let bot = app.state::<Bot>();
    let inbound = f.kind == "message.received";
    let response = bot.with(|db| {
        transact(db, |db| {
            dispatch(
                db,
                &app.state::<Arc<Agents>>(),
                &app.state::<Store>(),
                c,
                f,
                actions,
                groups,
            )
        })
    })?;
    if inbound
        && response
            .as_ref()
            .is_some_and(|v| v["body"]["status"] == "accepted")
    {
        let _ = app.emit("bot-inbox", ());
    }
    Ok(response)
}

// Limit outstanding deliveries to one per adapter. Never replay an uncertain write.
pub(super) fn next(
    db: &Db,
    store: &Store,
    c: &str,
    max: usize,
    actions: bool,
    groups: Groups,
) -> Result<Option<Value>> {
    db.execute(
        "UPDATE outbox SET state='unknown' WHERE channel=? AND state='sending' AND at<?",
        params![c, now_ms() - 60_000],
    )?;
    // An expired intake receipt must not block later replies on an idle desktop.
    db.execute(
        "DELETE FROM requests WHERE channel=? AND at<=?",
        params![c, now_ms() - 86_400_000],
    )?;
    let row = db
        .query_row(
            "SELECT o.id,o.task,o.text,
             CASE WHEN cd.delivery IS NOT NULL OR rd.delivery IS NOT NULL THEN rm.peer ELSE i.peer END,
             cd.delivery IS NOT NULL,coalesce(cd.proactive,0)
        FROM outbox o JOIN installs i ON o.channel=i.id
        LEFT JOIN room_delivery rd ON rd.delivery=o.id
        LEFT JOIN control_delivery cd ON cd.delivery=o.id
        LEFT JOIN rooms rm ON rm.channel=o.channel AND rm.confirmed=1
        LEFT JOIN control_rooms b ON b.channel=rm.channel
        WHERE i.id=?1 AND o.state='ready' AND o.at<=?2 AND (
            (cd.delivery IS NULL AND rd.delivery IS NULL AND i.approved=1)
         OR (rd.channel=i.id AND i.approved=1 AND rm.peer IS NOT NULL AND ?3 AND b.channel IS NULL)
         OR (cd.channel=i.id AND rm.peer=b.expected AND ?4 AND cd.task IS o.task
             AND (cd.pending IS NULL OR EXISTS(SELECT 1 FROM authorized_requests r WHERE r.id=cd.pending AND r.at>?5))
             AND NOT EXISTS(SELECT 1 FROM outbox prev JOIN control_delivery d ON d.delivery=prev.id
                WHERE prev.channel=i.id AND prev.state='ready' AND prev.rowid<o.rowid)))
        AND NOT EXISTS(SELECT 1 FROM outbox WHERE channel=?1 AND state='sending')
        ORDER BY o.rowid LIMIT 1",
            params![c, now_ms(),groups!=Groups::Off,groups==Groups::Control,now_ms()-86_400_000],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, bool>(4)?,
                    r.get::<_, bool>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((id, task, mut text, peer, control, proactive)) = row else {
        return Ok(None);
    };
    if proactive && rooms::quiet(db, c)? {
        db.execute("DELETE FROM outbox WHERE id=?", [id])?;
        return Ok(None);
    }
    if let Some(t) = task {
        let sql = if control {
            "SELECT sid,roots FROM tasks JOIN control_tasks ON task=id WHERE id=? AND channel=? AND managed=1"
        } else {
            "SELECT sid,roots FROM tasks JOIN grants ON task=id WHERE id=? AND channel=? AND managed=1"
        };
        let active = db
            .query_row(sql, params![t, c], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .optional()?;
        if !active.is_some_and(|(sid, key)| valid(store, &sid, &key)) {
            db.execute("DELETE FROM outbox WHERE id=?", [id])?;
            return Ok(None);
        }
    }
    let (route, _): (protocol::Route, String) = serde_json::from_str(&peer)?;
    if route.chat_type == "group" && text.len() > max {
        bail!("群聊状态超出协商上限")
    }
    if text.len() > max {
        let mut cut = max;
        while !text.is_char_boundary(cut) {
            cut -= 1
        }
        let rest = text.split_off(cut);
        protocol::enqueue(db, c, task, &rest)?;
    }
    db.execute(
        "UPDATE outbox SET text=?,state='sending',at=?,attempt=attempt+1 WHERE id=?",
        params![text, now_ms(), id],
    )?;
    let mut body = json!({"route":route,"text":text});
    if actions && body["route"]["chatType"] == "direct" {
        if let Some(buttons) = protocol::buttons(db, c, &id)? {
            body["actions"] = buttons;
        }
    }
    Ok(Some(frame(c, "message.send", &id, body)))
}

async fn serve(app: &AppHandle, c: &str, mut stdin: ChildStdin, stdout: ChildStdout) -> Result<()> {
    let bot = app.state::<Bot>();
    let mut reader = BufReader::new(stdout);
    let hello = timeout(Duration::from_secs(15), read(&mut reader, c))
        .await
        .map_err(|_| "插件握手超时")??;
    let b = &hello.body;
    if hello.kind == "plugin.error" {
        return Err(diagnostic(b).into());
    }
    if hello.kind != "plugin.hello"
        || !b["features"].is_array()
        || !b["pluginId"].is_string()
        || !b["pluginVersion"].is_string()
    {
        bail!("需要 plugin.hello")
    }
    let max = b["maxTextBytes"]
        .as_u64()
        .filter(|n| (128..=1048576).contains(n))
        .ok_or("消息上限无效")?
        .min(8192) as usize;
    let (actions, groups, features) = negotiate(b);
    write(
        &mut stdin,
        frame(
            c,
            "host.welcome",
            &new(),
            json!({"features":features,"maxTextBytes":max}),
        ),
    )
    .await?;
    if groups == Groups::Control {
        bot.group_control.lock().insert(c.into());
    }
    bot.status.lock().insert(c.into(), "已连接".into());
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let incoming = read(&mut reader, c);
        tokio::pin!(incoming);
        loop {
            tokio::select! {
                msg=&mut incoming=>{
                    let msg=msg?;
                    if msg.kind=="plugin.error" {return Err(diagnostic(&msg.body).into())}
                    if let Some(reply)=handle(app,c,msg,actions,groups)?{write(&mut stdin,reply).await?;}
                    break
                }
                _=tick.tick()=>{
                    let outgoing=bot.with(|db|transact(db,|db|next(db,&app.state::<Store>(),c,max,actions,groups)))?;
                    if let Some(m)=outgoing{write(&mut stdin,m).await?;}
                }
            }
        }
    }
}

#[test]
fn group_control_requires_both_features_and_diagnostics_are_bounded() {
    assert_eq!(
        negotiate(&json!({"features":["group_control"]})).1,
        Groups::Off
    );
    assert_eq!(negotiate(&json!({"features":["groups"]})).1, Groups::Query);
    assert_eq!(
        negotiate(&json!({"features":["groups","actions","group_control"]})),
        (
            true,
            Groups::Control,
            vec!["actions", "groups", "group_control"]
        )
    );
    assert_eq!(
        diagnostic(&json!({"code":"login_expired","detail":"private"})),
        "插件登录失效"
    );
    assert_eq!(diagnostic(&json!({"code":"private"})), "插件报告未知错误");
}
