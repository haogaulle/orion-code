//! Groups deliberately have a separate parser and output builder. They never
//! receive a direct-chat response, not even as a fallback after revocation.
use super::protocol::{Message, Route};
use super::*;
use chrono::Timelike;

fn hour_in(hour: i64, start: i64, end: i64) -> bool {
    if start <= end {
        hour >= start && hour < end
    } else {
        hour >= start || hour < end
    }
}
pub(super) fn quiet(db: &Db, c: &str) -> Result<bool> {
    let now = chrono::Local::now().hour() as i64;
    Ok(db
        .query_row("SELECT start,end FROM quiet WHERE channel=?", [c], |r| {
            Ok(hour_in(now, r.get(0)?, r.get(1)?))
        })
        .optional()?
        .unwrap_or(false))
}

pub(super) fn issue(db: &Db, c: &str, target: Option<(&str, &str, &str)>) -> Result<()> {
    let expected = if let Some((tenant, chat, sender)) = target {
        let route = Route {
            tenant_id: field(tenant, 256)?.into(),
            chat_id: field(chat, 256)?.into(),
            chat_type: "group".into(),
        };
        Some(serde_json::to_string(&(route, field(sender, 256)?))?)
    } else {
        None
    };
    db.execute("DELETE FROM rooms WHERE channel=? AND confirmed=0", [c])?;
    if db.execute(
        "INSERT OR IGNORE INTO rooms(channel,code,expires)
        SELECT id,?,? FROM installs WHERE id=? AND (approved=1 OR ?)",
        params![&new()[..12], now_ms() + 300_000, c, expected.is_some()],
    )? == 0
    {
        bail!("请检查插件实例、私聊配对或移除当前群聊")
    }
    if let Some(expected) = expected {
        db.execute(
            "INSERT INTO control_rooms VALUES(?,?)",
            params![c, expected],
        )?;
    }
    Ok(())
}

pub(super) fn confirm(db: &Db, c: &str, peer: &str) -> Result<()> {
    if db.execute("UPDATE rooms SET confirmed=1,expires=NULL WHERE channel=? AND peer=? AND code IS NULL AND expires>? AND confirmed=0",params![c,peer,now_ms()])?==0 {
        bail!("群聊配对信息已过期或变化")
    }
    Ok(())
}

pub(super) fn grant(db: &Db, c: &str, task: i64, enabled: bool) -> Result<()> {
    if !enabled {
        db.execute(
            "DELETE FROM control_tasks WHERE channel=? AND task=?",
            params![c, task],
        )?;
        db.execute(
            "DELETE FROM room_tasks WHERE channel=? AND task=?",
            params![c, task],
        )?;
        return Ok(());
    }
    let control = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM control_rooms WHERE channel=?)",
        [c],
        |r| r.get::<_, bool>(0),
    )?;
    let sql = if control {
        "INSERT OR IGNORE INTO control_tasks(channel,task)
         SELECT r.channel,t.id FROM rooms r JOIN control_rooms b USING(channel), tasks t
         WHERE r.channel=? AND t.id=? AND r.confirmed=1 AND r.peer=b.expected AND t.managed=1"
    } else {
        "INSERT OR IGNORE INTO room_tasks SELECT channel,task FROM rooms JOIN grants USING(channel)
         WHERE channel=? AND task=? AND confirmed=1"
    };
    if db.execute(sql, params![c, task])? != 1 {
        bail!("群聊未确认、任务不可共享或已授权")
    }
    Ok(())
}

fn enqueue(
    db: &Db,
    c: &str,
    task: Option<i64>,
    pending: Option<i64>,
    proactive: bool,
    text: &str,
) -> Result<()> {
    let id = new();
    db.execute(
        "INSERT INTO outbox(id,channel,task,text,at) VALUES(?,?,?,?,?)",
        params![id, c, task, text, now_ms()],
    )?;
    db.execute(
        "INSERT INTO control_delivery VALUES(?,?,?,?,?)",
        params![id, c, task, pending, proactive],
    )?;
    Ok(())
}

pub(super) fn resolve(db: &Db, c: &str, id: i64, task: Option<i64>, approved: bool) -> Result<()> {
    // Once assigned, even a queued intake receipt belongs to that task.
    db.execute("UPDATE outbox SET task=? WHERE id IN (SELECT delivery FROM control_delivery WHERE pending=?)",params![task,id])?;
    db.execute(
        "UPDATE control_delivery SET pending=NULL,task=? WHERE pending=?",
        params![task, id],
    )?;
    let text = match (approved, task) {
        (true, Some(t)) => format!("R{id} → T{t} 已确认，准备执行。"),
        (false, _) => format!("R{id} 已拒绝。"),
        _ => bail!("缺少任务编号"),
    };
    enqueue(db, c, task, None, false, &text)
}

fn send(db: &Db, c: &str, task: i64, proactive: bool) -> Result<bool> {
    let Some((state,control))=db.query_row(
        "SELECT state,control FROM tasks JOIN visible_room_tasks ON task=id JOIN rooms USING(channel)
         WHERE channel=? AND task=? AND confirmed=1 AND managed=1",
        params![c,task],|r|Ok((r.get::<_,String>(0)?,r.get::<_,bool>(1)?))).optional()? else {return Ok(false)};
    if control {
        let status = match state.as_str() {
            "starting" | "running" => "执行中",
            "failed" | "interrupted" => "执行失败",
            "done" | "stopped" => "本轮已结束",
            _ => "待桌面处理",
        };
        enqueue(
            db,
            c,
            Some(task),
            None,
            proactive,
            &format!("T{task} · {status}"),
        )?;
    } else {
        let id = new();
        db.execute(
            "INSERT INTO outbox(id,channel,task,text,at) VALUES(?,?,?,?,?)",
            params![
                id,
                c,
                task,
                format!("T{task} · {}", title(&state)),
                now_ms()
            ],
        )?;
        db.execute(
            "INSERT INTO room_delivery VALUES(?,?,?)",
            params![id, c, task],
        )?;
    }
    Ok(true)
}

pub(super) fn notify(db: &Db, task: i64) -> Result<()> {
    notify_state(db, task, false)
}

pub(super) fn notify_state(db: &Db, task: i64, control_only: bool) -> Result<()> {
    let mut stmt =
        db.prepare("SELECT channel FROM visible_room_tasks WHERE task=? AND control>=?")?;
    for c in stmt.query_map(params![task, control_only], |r| r.get::<_, String>(0))? {
        let c = c?;
        if !quiet(db, &c)? {
            send(db, &c, task, true)?;
        }
    }
    Ok(())
}

fn request(db: &Db, c: &str, task: Option<i64>, prompt: &str) -> Result<&'static str> {
    let Ok(prompt) = field(prompt, 1500) else {
        return Ok("invalid_event");
    };
    if let Some(t) = task {
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM control_tasks JOIN tasks ON task=id WHERE channel=? AND task=? AND managed=1)",params![c,t],|r|r.get::<_,bool>(0))? {
            enqueue(db,c,None,None,false,"任务不可用。")?;
            return Ok("accepted");
        }
    }
    if db.query_row("SELECT count(*) FROM requests WHERE channel=?", [c], |r| {
        r.get::<_, i64>(0)
    })? >= 20
    {
        return Ok("busy");
    }
    db.execute(
        "INSERT INTO requests(channel,task,prompt,at) VALUES(?,?,?,?)",
        params![c, task, prompt, now_ms()],
    )?;
    let id = db.last_insert_rowid();
    db.execute(
        "INSERT INTO control_requests VALUES(?,?,?)",
        params![id, c, task],
    )?;
    enqueue(
        db,
        c,
        task,
        Some(id),
        false,
        &format!("R{id} 已接收，待桌面确认。"),
    )?;
    Ok("accepted")
}

fn number(text: &str) -> Option<i64> {
    let n = text.strip_prefix('T')?;
    if !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok().filter(|n| *n > 0)
}

fn command(db: &Db, c: &str, t: &str, control: bool) -> Result<&'static str> {
    if t == "/oc inbox" {
        let mut stmt = db.prepare(
            "SELECT task FROM visible_room_tasks WHERE channel=? ORDER BY task DESC LIMIT 20",
        )?;
        let mut any = false;
        for id in stmt.query_map([c], |r| r.get::<_, i64>(0))? {
            any |= send(db, c, id?, false)?;
        }
        if control && !any {
            enqueue(db, c, None, None, false, "暂无可见任务。")?;
        }
        return Ok("accepted");
    }
    if let Some(id) = t.strip_prefix("/oc status ").and_then(number) {
        if !send(db, c, id, false)? && control {
            enqueue(db, c, None, None, false, "任务不可用。")?;
        }
        return Ok("accepted");
    }
    if control {
        if let Some(prompt) = t.strip_prefix("/oc new ") {
            return request(db, c, None, prompt);
        }
        if let Some((id, prompt)) = t.strip_prefix("/oc ask ").and_then(|s| s.split_once(' ')) {
            if let Some(task) = number(id) {
                return request(db, c, Some(task), prompt);
            }
        }
    }
    Ok("forbidden")
}

pub(super) fn receive(
    db: &Db,
    c: &str,
    event: &str,
    m: Message,
    negotiated: bool,
) -> Result<&'static str> {
    if m.mentioned != Some(true)
        || m.route.chat_type != "group"
        || [
            &m.route.tenant_id,
            &m.route.chat_id,
            &m.sender_id,
            &m.message_id,
        ]
        .iter()
        .any(|v| field(v, 256).is_err())
        || field(&m.text, 32768).is_err()
    {
        return Ok("forbidden");
    }
    let Some((owner,expected,code,expires,room,confirmed))=db.query_row(
        "SELECT i.peer,b.expected,r.code,r.expires,r.peer,r.confirmed FROM installs i JOIN rooms r ON r.channel=i.id
         LEFT JOIN control_rooms b USING(channel) WHERE i.id=? AND (b.channel IS NOT NULL OR i.approved=1)",
        [c],|r|Ok((r.get::<_,Option<String>>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?,
        r.get::<_,Option<i64>>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,bool>(5)?))).optional()? else{return Ok("not_bound")};
    let peer = serde_json::to_string(&(&m.route, &m.sender_id))?;
    let control = expected.is_some();
    if let Some(expected) = expected {
        if !negotiated {
            return Ok("unsupported_feature");
        }
        if expected != peer {
            return Ok("forbidden");
        }
    } else {
        let (dm, sender): (Route, String) = serde_json::from_str(&owner.ok_or("私聊未绑定")?)?;
        if dm.tenant_id != m.route.tenant_id || sender != m.sender_id {
            return Ok("forbidden");
        }
    }
    let t = m.text.trim();
    let pairing = !confirmed
        && expires.is_some_and(|v| v > now_ms())
        && code
            .as_deref()
            .is_some_and(|s| t.strip_prefix("/oc group ") == Some(s));
    if !pairing && (!confirmed || room.as_deref() != Some(&peer)) {
        return Ok("not_bound");
    }
    let msg = serde_json::to_string(&(&peer, &m.message_id))?;
    if db.execute(
        "INSERT OR IGNORE INTO inbox VALUES(?,?,?,?)",
        params![c, event, msg, now_ms()],
    )? == 0
    {
        return Ok("duplicate");
    }
    if pairing {
        db.execute(
            "UPDATE rooms SET peer=?,code=NULL WHERE channel=?",
            params![peer, c],
        )?;
        return Ok("accepted");
    }
    let status = command(db, c, t, control)?;
    if status == "busy" {
        db.execute(
            "DELETE FROM inbox WHERE channel=? AND event=?",
            params![c, event],
        )?;
    }
    Ok(status)
}

#[test]
fn quiet_crosses_midnight() {
    assert!(hour_in(23, 22, 7) && hour_in(5, 22, 7));
    assert!(!hour_in(7, 22, 7) && !hour_in(13, 22, 7));
    assert!(hour_in(10, 10, 12) && !hour_in(12, 10, 12));
}
