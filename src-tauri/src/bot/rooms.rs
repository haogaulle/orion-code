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

fn send(db: &Db, c: &str, task: i64) -> Result<()> {
    let state = db
        .query_row(
            "SELECT state FROM tasks JOIN room_tasks ON task=id JOIN rooms USING(channel)
        WHERE channel=? AND task=? AND confirmed=1 AND managed=1",
            params![c, task],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    if let Some(state) = state {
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
    Ok(())
}

pub(super) fn notify(db: &Db, task: i64) -> Result<()> {
    let mut stmt = db.prepare("SELECT channel FROM room_tasks WHERE task=?")?;
    for c in stmt.query_map([task], |r| r.get::<_, String>(0))? {
        let c = c?;
        if !quiet(db, &c)? {
            send(db, &c, task)?
        }
    }
    Ok(())
}

pub(super) fn receive(db: &Db, c: &str, event: &str, m: Message) -> Result<&'static str> {
    if m.mentioned != Some(true)
        || m.route.chat_type != "group"
        || field(&m.route.chat_id, 256).is_err()
        || field(&m.message_id, 256).is_err()
    {
        return Ok("forbidden");
    }
    let Some((owner,code,expires,room,confirmed))=db.query_row(
        "SELECT i.peer,r.code,r.expires,r.peer,r.confirmed FROM installs i JOIN rooms r ON r.channel=i.id WHERE i.id=? AND i.approved=1",
        [c],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<i64>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,bool>(4)?))).optional()? else{return Ok("not_bound")};
    let (dm, sender): (Route, String) = serde_json::from_str(&owner)?;
    if dm.tenant_id != m.route.tenant_id || sender != m.sender_id {
        return Ok("forbidden");
    }
    let peer = serde_json::to_string(&(&m.route, &m.sender_id))?;
    let pairing = !confirmed
        && expires.is_some_and(|v| v > now_ms())
        && code
            .as_deref()
            .is_some_and(|s| m.text.trim().strip_prefix("/oc group ") == Some(s));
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
    } else {
        let t = m.text.trim();
        if t == "/oc inbox" {
            let mut stmt = db.prepare(
                "SELECT task FROM room_tasks WHERE channel=? ORDER BY task DESC LIMIT 20",
            )?;
            for id in stmt.query_map([c], |r| r.get::<_, i64>(0))? {
                send(db, c, id?)?
            }
        } else if let Some(id) = t
            .strip_prefix("/oc status T")
            .and_then(|v| v.parse::<i64>().ok())
        {
            send(db, c, id)?;
        } else {
            return Ok("forbidden");
        }
    }
    Ok("accepted")
}

#[test]
fn quiet_crosses_midnight() {
    assert!(hour_in(23, 22, 7) && hour_in(5, 22, 7));
    assert!(!hour_in(7, 22, 7) && !hour_in(13, 22, 7));
    assert!(hour_in(10, 10, 12) && !hour_in(12, 10, 12));
}
