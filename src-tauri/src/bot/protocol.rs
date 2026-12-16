use super::*;
use chrono::Timelike;

#[derive(Deserialize, serde::Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Route {
    pub(super) tenant_id: String,
    pub(super) chat_id: String,
    pub(super) chat_type: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Message {
    pub(super) route: Route,
    pub(super) sender_id: String,
    pub(super) message_id: String,
    pub(super) text: String,
    #[serde(rename = "replyTo")]
    _reply: Option<String>,
}

pub(super) fn enqueue(db: &Db, c: &str, task: Option<i64>, text: &str) -> Result<()> {
    db.execute(
        "INSERT INTO outbox(id,channel,task,text,at) VALUES(?,?,?,?,?)",
        params![new(), c, task, text, now_ms()],
    )?;
    Ok(())
}

fn hour_in(hour: i64, start: i64, end: i64) -> bool {
    if start <= end {
        hour >= start && hour < end
    } else {
        hour >= start || hour < end
    }
}

fn quiet(db: &Db, c: &str) -> Result<bool> {
    let now = chrono::Local::now().hour() as i64;
    Ok(db
        .query_row("SELECT start,end FROM quiet WHERE channel=?", [c], |r| {
            Ok(hour_in(now, r.get(0)?, r.get(1)?))
        })
        .optional()?
        .unwrap_or(false))
}

pub(super) fn notify(db: &Db, id: i64, text: &str) -> Result<()> {
    let mut stmt = db.prepare("SELECT channel FROM grants WHERE task=?")?;
    for c in stmt.query_map([id], |r| r.get::<_, String>(0))? {
        let c = c?;
        if !quiet(db, &c)? {
            enqueue(db, &c, Some(id), text)?;
        }
    }
    Ok(())
}

pub(super) fn render_question(task: i64, id: i64, q: &Question) -> String {
    let a = &q.questions[0];
    let mut s = format!(
        "T{task} · Q{id}（Agent 提问）\n{}\n",
        agent::item::clip(&a.question, 500)
    );
    for (i, opt) in a.options.iter().enumerate() {
        s.push_str(&format!(
            "{}. {}\n",
            i + 1,
            agent::item::clip(&opt.label, 100)
        ));
    }
    format!("{s}回复 /oc answer Q{id} 选项号")
}

fn number(s: &str, prefix: char) -> Option<i64> {
    s.strip_prefix(prefix)?
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
}

fn summary(db: &Db, c: &str, task: Option<i64>) -> Result<()> {
    let mut stmt=db.prepare("SELECT id,goal,CASE WHEN state='done' AND EXISTS(SELECT 1 FROM reviews r WHERE r.task=tasks.id AND r.report<>'') THEN 'verified' ELSE state END FROM tasks JOIN grants ON task=id WHERE channel=?1 AND (?2 IS NULL OR id=?2) ORDER BY updated DESC LIMIT 20")?;
    let mut found = false;
    for row in stmt.query_map(params![c, task], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        found = true;
        let (id, goal, state) = row?;
        enqueue(
            db,
            c,
            Some(id),
            &format!(
                "T{id} · {} · {}",
                if state == "verified" {
                    "验收通过，报告见桌面"
                } else {
                    title(&state)
                },
                agent::item::clip(&goal, 180)
            ),
        )?;
        if task.is_some() {
            let mut qs = db.prepare("SELECT id,content FROM questions WHERE task=?")?;
            for q in qs.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
                let (qid, raw) = q?;
                offer(db, c, id, qid, &serde_json::from_str(&raw)?)?;
            }
        }
    }
    if !found {
        enqueue(db, c, None, "暂无可见任务，请在桌面授权。")?;
    }
    Ok(())
}

const HELP:&str="/oc new 任务描述（需桌面选择范围）\n/oc inbox 查看任务\n/oc status T1 查看进度\n/oc use T1 选中任务后可直接发追加请求\n/oc ask T1 追加请求（需桌面确认）\n/oc answer Q1 2 选择答案\n/oc stop T1 停止本轮";

fn route(db: &Db, agents: &Agents, c: &str, text: &str) -> Result<()> {
    let text = text.trim();
    let command = text.strip_prefix("/oc ");
    let mut words = command.unwrap_or("").split_whitespace();
    let op = words.next().unwrap_or("");
    let first = words.next().unwrap_or("");
    let rest = words.next();
    let extra = words.next().is_some();
    if matches!(
        text,
        "/oc inbox" | "任务" | "待办" | "有哪些任务" | "今天有什么要我处理？"
    ) {
        return summary(db, c, None);
    }
    if op == "workspace" {
        return enqueue(
            db,
            c,
            None,
            "Nova 无权创建或删除工作区，请在 OC 侧栏手动操作。",
        );
    }
    if op == "new" {
        let prompt = command
            .unwrap_or("")
            .trim_start()
            .strip_prefix(op)
            .unwrap_or("")
            .trim();
        if field(prompt, 1500).is_err() {
            return enqueue(db, c, None, "请输入 1 至 1500 字的任务请求。");
        }
        if db.query_row("SELECT count(*) FROM requests WHERE channel=?", [c], |r| {
            r.get::<_, i64>(0)
        })? >= 20
        {
            return enqueue(db, c, None, "请先处理桌面待确认请求。");
        }
        db.execute(
            "INSERT INTO requests(channel,task,prompt,at) VALUES(?,NULL,?,?)",
            params![c, prompt, now_ms()],
        )?;
        return enqueue(db, c, None, "请求已送到 OC，等待桌面选择工作范围并确认。");
    }
    if op == "answer" && !extra {
        if let (Some(id), Some(index)) = (
            number(first, 'Q'),
            rest.and_then(|s| s.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1)),
        ) {
            let row=db.query_row("SELECT q.content,q.turn,t.sid,q.task FROM questions q JOIN tasks t ON t.id=q.task AND q.turn=t.turn JOIN grants g ON g.task=t.id WHERE q.id=? AND g.channel=? AND t.managed=1",
                params![id,c],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?))).optional()?;
            if let Some((content, turn, sid, task)) = row {
                let q: Question = serde_json::from_str(&content)?;
                if single_choice(&q) {
                    let a = &q.questions[0];
                    if let Some(choice) = a.options.get(index) {
                        let answers = [(a.id.clone(), vec![choice.label.clone()])].into();
                        if agent::answer_turn(agents, &sid, Some(&turn), q.request_id, answers)
                            .is_ok()
                        {
                            db.execute("DELETE FROM questions WHERE id=?", [id])?;
                            return enqueue(db, c, Some(task), "已将选择交给当前轮次。");
                        }
                    }
                }
            }
        }
        return enqueue(db, c, None, "问题不可用、已回答或选项无效。");
    }
    let focused = || -> Result<Option<i64>> {
        Ok(db
            .query_row(
                "SELECT focus FROM installs WHERE id=? AND focused>?",
                params![c, now_ms() - 86_400_000],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten())
    };
    let plain = command.is_none() && !text.starts_with('/');
    let id = if plain || (op == "status" && first.is_empty()) {
        focused()?
    } else {
        number(first, 'T')
    };
    let Some(task) = id else {
        return enqueue(db, c, None, HELP);
    };
    let row=db.query_row("SELECT t.sid,t.turn FROM grants g JOIN tasks t ON g.task=t.id WHERE g.channel=? AND t.id=? AND t.managed=1",params![c,task],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
    let Some((sid, turn)) = row else {
        return enqueue(db, c, None, "任务不可用。");
    };
    match op {
        "use" | "status" if rest.is_none() => {
            if op == "use" {
                db.execute(
                    "UPDATE installs SET focus=?,focused=? WHERE id=?",
                    params![task, now_ms(), c],
                )?;
            }
            summary(db, c, Some(task))
        }
        "stop" if rest.is_none() => {
            let msg = if agent::stop_turn(agents, &sid, Some(&turn)) {
                "已请求停止，等待进程退出。"
            } else {
                "当前轮次已结束。"
            };
            enqueue(db, c, Some(task), msg)
        }
        "ask" | "" if plain || op == "ask" => {
            let prompt = if plain {
                text.to_string()
            } else {
                command
                    .unwrap_or("")
                    .trim_start()
                    .strip_prefix("ask")
                    .unwrap_or("")
                    .trim_start()
                    .strip_prefix(first)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            };
            if field(&prompt, 1500).is_err() {
                return enqueue(db, c, None, "请输入 1 至 1500 字的任务请求。");
            }
            if db.query_row("SELECT count(*) FROM requests WHERE channel=?", [c], |r| {
                r.get::<_, i64>(0)
            })? >= 20
            {
                return enqueue(db, c, None, "请先处理桌面待确认请求。");
            }
            db.execute(
                "INSERT INTO requests(channel,task,prompt,at) VALUES(?,?,?,?)",
                params![c, task, prompt, now_ms()],
            )?;
            enqueue(
                db,
                c,
                Some(task),
                &format!("T{task} 请求已送达，等待桌面确认。"),
            )
        }
        _ => enqueue(db, c, None, HELP),
    }
}

pub(super) fn confirm(db: &Db, channel: &str, peer: &str) -> Result<()> {
    if db.execute(
        "UPDATE installs SET approved=1,expires=NULL
         WHERE id=? AND peer=? AND code IS NULL AND expires>? AND approved=0",
        params![channel, peer, now_ms()],
    )? != 1
    {
        bail!("配对已过期或账号已变化")
    }
    enqueue(
        db,
        channel,
        None,
        "配对成功。发送 /oc new 任务描述，或用 /oc inbox 查看已授权任务。",
    )
}

// Sender, tenant and direct chat must all match, even on a previously paired connection.
pub(super) fn receive(
    db: &Db,
    agents: &Agents,
    c: &str,
    event: &str,
    m: Message,
) -> Result<&'static str> {
    if m.route.chat_type != "direct"
        || [
            &m.route.tenant_id,
            &m.route.chat_id,
            &m.sender_id,
            &m.message_id,
        ]
        .iter()
        .any(|s| field(s, 256).is_err())
        || field(&m.text, 32768).is_err()
    {
        return Ok("forbidden");
    }
    let peer = serde_json::to_string(&(&m.route, &m.sender_id))?;
    let (approved, current, code, expires) = db.query_row(
        "SELECT approved,peer,code,expires FROM installs WHERE id=?",
        [c],
        |r| {
            Ok((
                r.get::<_, bool>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        },
    )?;
    let pairing = !approved
        && expires.is_some_and(|ts| ts > now_ms())
        && code
            .as_deref()
            .is_some_and(|v| Some(v) == m.text.trim().strip_prefix("/oc pair "));
    if !pairing && (!approved || current.as_deref() != Some(peer.as_str())) {
        return Ok("not_bound");
    }
    let msg_key = serde_json::to_string(&(&peer, &m.message_id))?;
    if db.execute(
        "INSERT OR IGNORE INTO inbox VALUES(?,?,?,?)",
        params![c, event, msg_key, now_ms()],
    )? == 0
    {
        return Ok("duplicate");
    }
    if pairing {
        db.execute(
            "UPDATE installs SET peer=?,code=NULL WHERE id=?",
            params![peer, c],
        )?;
    } else {
        route(db, agents, c, &m.text)?;
    }
    Ok("accepted")
}

// Link each message to the pending question so resolving it also cancels queued copies.
pub(super) fn offer(db: &Db, c: &str, task: i64, qid: i64, q: &Question) -> Result<()> {
    let delivery = new();
    db.execute(
        "INSERT INTO outbox(id,channel,task,text,at) VALUES(?,?,?,?,?)",
        params![delivery, c, task, render_question(task, qid, q), now_ms()],
    )?;
    db.execute("INSERT INTO offers VALUES(?,?)", params![delivery, qid])?;
    Ok(())
}

pub(super) fn buttons(db: &Db, c: &str, delivery: &str) -> Result<Option<Value>> {
    let row=db.query_row("SELECT q.id,q.content FROM offers o JOIN questions q ON q.id=o.question WHERE o.delivery=?",
        [delivery],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional()?;
    let Some((id, raw)) = row else {
        return Ok(None);
    };
    let q: Question = serde_json::from_str(&raw)?;
    db.execute("DELETE FROM buttons WHERE delivery=?", [delivery])?;
    let mut actions = Vec::new();
    for (n, opt) in q.questions[0].options.iter().enumerate() {
        let handle = new();
        let label = format!(
            "{}. {}",
            n + 1,
            opt.label.chars().take(48).collect::<String>()
        );
        db.execute("INSERT INTO buttons(handle,channel,question,choice,delivery,expires) VALUES(?,?,?,?,?,?)",
            params![handle,c,id,n+1,delivery,now_ms()+900_000])?;
        actions.push(json!({"handle":handle,"label":label}));
    }
    Ok(Some(json!(actions)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Tap {
    pub(super) route: Route,
    pub(super) sender_id: String,
    pub(super) message_id: String,
    handle: String,
}

pub(super) fn interaction(
    db: &Db,
    agents: &Agents,
    c: &str,
    event: &str,
    tap: Tap,
) -> Result<&'static str> {
    if tap.route.chat_type != "direct" {
        return Ok("forbidden");
    }
    let peer = serde_json::to_string(&(&tap.route, &tap.sender_id))?;
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM installs WHERE id=? AND approved=1 AND peer=?)",
        params![c, peer],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok("forbidden");
    }
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM inbox WHERE channel=? AND event=?)",
        params![c, event],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok("duplicate");
    }
    let row=db.query_row("SELECT question,choice,message FROM buttons WHERE channel=? AND handle=? AND expires>?",params![c,tap.handle,now_ms()],
        |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<String>>(2)?))).optional()?;
    let Some((id, choice, message)) = row else {
        return Ok("stale");
    };
    let Some(message) = message else {
        return Ok("busy");
    };
    if message != tap.message_id {
        return Ok("forbidden");
    }
    db.execute(
        "INSERT INTO inbox(channel,event,at) VALUES(?,?,?)",
        params![c, event, now_ms()],
    )?;
    route(db, agents, c, &format!("/oc answer Q{id} {choice}"))?;
    Ok("accepted")
}

#[test]
fn quiet_crosses_midnight() {
    assert!(hour_in(23, 22, 7) && hour_in(5, 22, 7));
    assert!(!hour_in(7, 22, 7) && !hour_in(13, 22, 7));
    assert!(hour_in(10, 10, 12) && !hour_in(12, 10, 12));
}
