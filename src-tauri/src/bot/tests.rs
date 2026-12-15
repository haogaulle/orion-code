use super::*;
use crate::store::Repo;

fn database() -> Db {
    let db = initialize(Db::open_in_memory().unwrap()).unwrap();
    db.execute(
        "INSERT INTO installs(id,exe,script,code,expires) VALUES('c','','','abcdef',?)",
        [now_ms() + 60_000],
    )
    .unwrap();
    db
}

fn input(id: &str, text: &str) -> Value {
    json!({"route":{"tenantId":"org","chatId":"dm","chatType":"direct"},"senderId":"alice","messageId":id,"text":text})
}
fn receive(db: &Db, c: &str, id: &str, m: Value) -> String {
    transact(db, |db| {
        protocol::receive(db, &Agents::default(), c, id, serde_json::from_value(m)?)
    })
    .unwrap()
    .to_string()
}
fn send(db: &Db, id: &str, text: &str) -> String {
    receive(db, "c", id, input(id, text))
}
fn paired() -> Db {
    let db = database();
    assert_eq!(send(&db, "1", "/oc pair abcdef"), "accepted");
    assert_eq!(send(&db, "2", "/oc inbox"), "not_bound");
    db.execute("UPDATE installs SET approved=1", []).unwrap();
    db
}

#[test]
fn pairing_requires_direct_identity_and_confirmation() {
    let db = database();
    let mut group = input("0", "/oc pair abcdef");
    group["route"]["chatType"] = json!("group");
    assert_eq!(receive(&db, "c", "0", group), "forbidden");
    assert_eq!(send(&db, "1", "/oc pair 000000"), "not_bound");
    assert_eq!(send(&db, "2", "/oc pair abcdef"), "accepted");
    assert_eq!(send(&db, "3", "/oc pair abcdef"), "not_bound");
    db.execute("UPDATE installs SET approved=1", []).unwrap();
    for path in ["/senderId", "/route/tenantId", "/route/chatId"] {
        let mut m = input("4", "/oc new inspect");
        *m.pointer_mut(path).unwrap() = json!("bob");
        assert_eq!(receive(&db, "c", "4", m), "not_bound");
    }
    assert!(list(&db, "SELECT * FROM requests").unwrap().is_empty());
}

#[test]
fn no_platform_injection_or_duplicate_operations() {
    let db = paired();
    let mut m = input("7", "/oc new help");
    m["action"] = json!("git.push");
    assert!(serde_json::from_value::<protocol::Message>(m).is_err());
    assert_eq!(send(&db, "8", "/oc new help"), "accepted");
    assert_eq!(send(&db, "8", "/oc new help"), "duplicate");
    assert_eq!(
        receive(&db, "c", "9", input("8", "/oc new help")),
        "duplicate"
    );
    assert_eq!(list(&db, "SELECT * FROM requests").unwrap().len(), 1);
    assert_eq!(send(&db, "10", "/oc ask T999 ignored"), "accepted");
    assert_eq!(list(&db, "SELECT * FROM requests").unwrap().len(), 1);
}

#[test]
fn scoped_preferences_override_and_forget() {
    let db = database();
    let a = Scope::Workspace("a".into());
    let b = Scope::Workspace("b".into());
    db.execute("INSERT INTO memory VALUES(1,'','style','short',0)", [])
        .unwrap();
    db.execute(
        "INSERT INTO memory VALUES(2,?,'style','long',1)",
        [serde_json::to_string(&a).unwrap()],
    )
    .unwrap();
    assert_eq!(preferences(&db, &a).unwrap(), "• style = long\n");
    assert_eq!(preferences(&db, &b).unwrap(), "• style = short\n");
    db.execute("DELETE FROM memory WHERE id=2", []).unwrap();
    assert!(!preferences(&db, &a).unwrap().contains("long"));
}

#[test]
fn restart_preserves_terminal_states_and_invalidates_live_work() {
    let db = paired();
    for state in [
        "done", "failed", "running", "waiting", "stopped", "starting",
    ] {
        db.execute(
            "INSERT INTO tasks(sid,goal,state,updated) VALUES(?1,'work',?1,0)",
            [state],
        )
        .unwrap();
    }
    db.execute("INSERT INTO questions VALUES(1,3,'t','r','{}')", [])
        .unwrap();
    db.execute(
        "INSERT INTO outbox VALUES('n','c',NULL,'notice',0,'sending',1)",
        [],
    )
    .unwrap();
    let db = initialize(db).unwrap();
    assert_eq!(
        list(&db, "SELECT id FROM tasks WHERE state='interrupted'")
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        list(&db, "SELECT id FROM tasks WHERE state=sid")
            .unwrap()
            .len(),
        3
    );
    assert!(list(&db, "SELECT * FROM questions").unwrap().is_empty());
    assert_eq!(
        list(&db, "SELECT state FROM outbox").unwrap()[0]["state"],
        "unknown"
    );
}

#[test]
fn stale_turn_cannot_finish_current_task() {
    let db = paired();
    db.execute(
        "INSERT INTO tasks(sid,goal,state,updated) VALUES('s','inspect','starting',0)",
        [],
    )
    .unwrap();
    transition(&db, "s", "current", "running", true).unwrap();
    transition(&db, "s", "old", "done", false).unwrap();
    assert_eq!(
        list(&db, "SELECT state FROM tasks").unwrap()[0]["state"],
        "running"
    );
    transition(&db, "s", "current", "stopped", false).unwrap();
    assert_eq!(
        list(&db, "SELECT state FROM history").unwrap()[0]["state"],
        "stopped"
    );
}

#[test]
fn only_simple_nonsecret_questions_are_forwarded() {
    let mut q:Question=serde_json::from_value(json!({"requestId":"r","status":"pending","questions":[{"id":"a","question":"pick","options":[{"label":"x"}]}]})).unwrap();
    assert!(single_choice(&q));
    q.questions[0].secret = true;
    assert!(!single_choice(&q));
    q.questions[0].secret = false;
    q.asynchronous = true;
    assert!(!single_choice(&q));
    q.asynchronous = false;
    q.questions[0].multi_select = true;
    assert!(!single_choice(&q));
}

#[test]
fn approved_new_task_focus_handoff_and_scope_revocation() {
    let root = std::env::temp_dir().join(new());
    let store = Store::load(root.clone()).unwrap();
    store
        .write(|d| {
            d.repos.push(Repo {
                id: "r".into(),
                name: "repo".into(),
                path: root.to_string_lossy().into_owned(),
                origin_url: None,
                added_at: 0,
                run_configs: vec![],
            });
            Ok(())
        })
        .unwrap();
    let db = paired();
    send(&db, "3", "/oc new inspect");
    let cmd = || Command::Assign {
        id: 1,
        scope: Scope::Repo("r".into()),
        agent: "codex".into(),
    };
    let (m, p) = transact(&db, |db| prepare(db, &store, cmd())).unwrap();
    assert!(p.contains("inspect"));
    assert_eq!(m.access, "readonly");
    assert!(transact(&db, |db| prepare(db, &store, cmd())).is_err());
    transition(&db, &m.id, "turn1", "running", true).unwrap();
    transition(&db, &m.id, "turn1", "done", false).unwrap();
    send(&db, "4", "/oc use T1");
    send(&db, "5", "next step");
    db.execute("UPDATE tasks SET note='use evidence'", [])
        .unwrap();
    let (m2, p2) = transact(&db, |db| prepare(db, &store, Command::Accept { id: 2 })).unwrap();
    assert_ne!(m.id, m2.id);
    assert!(p2.contains("use evidence") && p2.contains("next step"));
    assert_eq!(list(&db, "SELECT id FROM tasks").unwrap().len(), 1);
    assert!(!list(&db, "SELECT * FROM outbox").unwrap().is_empty());
    store
        .write(|d| {
            d.sessions
                .last_mut()
                .unwrap()
                .extra_scopes
                .push(Scope::Repo("r".into()));
            Ok(())
        })
        .unwrap();
    audit(&db, &store).unwrap();
    assert!(list(&db, "SELECT * FROM grants").unwrap().is_empty());
    assert!(list(&db, "SELECT * FROM outbox WHERE task=1")
        .unwrap()
        .is_empty());
    send(&db, "6", "/oc ask T1 unauthorized");
    assert!(list(&db, "SELECT * FROM requests").unwrap().is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn interactive_offers_expire_and_are_bound_to_one_peer_message() {
    let db = paired();
    db.execute("INSERT INTO tasks(id,sid,goal,state,turn,updated,managed) VALUES(1,'session','work','running','turn',0,1)",[]).unwrap();
    db.execute("INSERT INTO grants VALUES('c',1)", []).unwrap();
    let mut q:Question=serde_json::from_value(json!({"requestId":"r","status":"pending","questions":[{"id":"a","question":"pick","options":[{"label":"x"},{"label":"y"}]}]})).unwrap();
    save_question(&db, "session", "turn", &q).unwrap();
    let delivery = list(&db, "SELECT id FROM outbox").unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let actions = protocol::buttons(&db, "c", &delivery).unwrap().unwrap();
    assert_eq!(actions.as_array().unwrap().len(), 2);
    let tap = |mid: &str, sender: &str| {
        serde_json::from_value(
            json!({"route":{"tenantId":"org","chatId":"dm","chatType":"direct"},
            "senderId":sender,"messageId":mid,"handle":actions[0]["handle"]}),
        )
        .unwrap()
    };
    let agents = Agents::default();
    let act = |mid: &str, sender: &str| {
        protocol::interaction(&db, &agents, "c", "tap", tap(mid, sender)).unwrap()
    };
    assert_eq!(act("42", "alice"), "busy");
    channel::receipt(
        &db,
        "c",
        "delivery.ok",
        &json!({"forId":delivery,"messageId":"42"}),
    )
    .unwrap();
    assert_eq!(act("42", "bob"), "forbidden");
    assert_eq!(act("43", "alice"), "forbidden");
    db.execute("UPDATE buttons SET expires=0", []).unwrap();
    assert_eq!(act("42", "alice"), "stale");
    q.status = "cancelled".into();
    save_question(&db, "session", "turn", &q).unwrap();
    assert!(list(&db, "SELECT * FROM buttons").unwrap().is_empty());
    q.status = "pending".into();
    save_question(&db, "session", "turn", &q).unwrap();
    transition(&db, "session", "turn", "stopped", false).unwrap();
    assert!(
        list(&db, "SELECT * FROM outbox WHERE text LIKE '%/oc answer%'")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn delivery_is_bounded_deduplicated_and_unknown_is_not_retried() {
    let root = std::env::temp_dir().join(new());
    let store = Store::load(root.clone()).unwrap();
    let db = paired();
    protocol::enqueue(&db, "c", None, &"中".repeat(60)).unwrap();
    let first = channel::next(&db, &store, "c", 128, false, false)
        .unwrap()
        .unwrap();
    assert!(first["body"]["text"].as_str().unwrap().len() <= 128);
    assert!(channel::next(&db, &store, "c", 128, false, false)
        .unwrap()
        .is_none());
    channel::receipt(
        &db,
        "c",
        "event.error",
        &json!({"forId":first["id"],"code":"delivery_unknown"}),
    )
    .unwrap();
    let rest = channel::next(&db, &store, "c", 128, false, false)
        .unwrap()
        .unwrap();
    assert_ne!(first["id"], rest["id"]);
    channel::receipt(
        &db,
        "c",
        "delivery.ok",
        &json!({"forId":rest["id"],"messageId":"m1"}),
    )
    .unwrap();
    assert!(channel::next(&db, &store, "c", 128, false, false)
        .unwrap()
        .is_none());
    assert_eq!(
        list(&db, "SELECT state FROM outbox").unwrap()[0]["state"],
        "unknown"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn unpaired_or_other_channels_cannot_reuse_focus_or_grants() {
    let db = paired();
    db.execute("INSERT INTO tasks(id,sid,goal,state,turn,updated,managed) VALUES(1,'s','private-title','running','t',0,1)",[]).unwrap();
    db.execute("INSERT INTO grants VALUES('c',1)", []).unwrap();
    db.execute("INSERT INTO installs(id,exe,script,peer,approved) SELECT 'b','','',peer,1 FROM installs WHERE id='c'",[]).unwrap();
    send(&db, "focus", "/oc use T1");
    for (i, text) in [
        "continue",
        "/oc status T1",
        "/oc inbox",
        "/oc ask T1 continue",
    ]
    .iter()
    .enumerate()
    {
        let id = i.to_string();
        assert_eq!(receive(&db, "b", &id, input(&id, text)), "accepted");
    }
    assert!(list(&db, "SELECT * FROM requests").unwrap().is_empty());
    assert!(list(
        &db,
        "SELECT * FROM outbox WHERE channel='b' AND text LIKE '%private-title%'"
    )
    .unwrap()
    .is_empty());
    transition(&db, "s", "desktop", "running", false).unwrap();
    assert!(list(&db, "SELECT * FROM grants").unwrap().is_empty());
    assert!(list(&db, "SELECT * FROM installs WHERE focus IS NOT NULL")
        .unwrap()
        .is_empty());
}

fn project() -> Result<(Db, Store, std::path::PathBuf)> {
    let root = std::env::temp_dir().join(new());
    let store = Store::load(root.clone())?;
    store.write(|d| {
        d.repos.push(Repo {
            id: "r".into(),
            name: "repo".into(),
            path: root.to_string_lossy().into_owned(),
            origin_url: None,
            added_at: 0,
            run_configs: vec![],
        });
        Ok(())
    })?;
    let db = paired();
    prepare(
        &db,
        &store,
        Command::Start {
            agent: "codex".into(),
            goal: "private".into(),
            scope: Scope::Repo("r".into()),
        },
    )?;
    db.execute_batch("UPDATE tasks SET state='done',note='confidential'; INSERT INTO grants VALUES('c',1); DELETE FROM outbox;")?;
    Ok((db, store, root))
}

#[test]
fn group_only_gets_explicit_status_and_revocation_cancels_delivery() -> Result<()> {
    let (db, store, root) = project()?;
    let group = |id: &str, text: &str| json!({"route":{"tenantId":"org","chatId":"room1","chatType":"group"},"senderId":"alice","messageId":id,"text":text,"mentioned":true});
    db.execute(
        "INSERT INTO rooms(channel,code,expires) VALUES('c','code',?)",
        [now_ms() + 60000],
    )?;
    for path in ["/senderId", "/route/tenantId", "/mentioned"] {
        let mut bad = group("3", "/oc group code");
        *bad.pointer_mut(path).unwrap() = if path == "/mentioned" {
            json!(false)
        } else {
            json!("another")
        };
        assert_eq!(receive(&db, "c", "3", bad), "forbidden");
    }
    assert_eq!(
        receive(&db, "c", "3", group("3", "/oc group code")),
        "accepted"
    );
    assert_eq!(receive(&db, "c", "4", group("4", "/oc inbox")), "not_bound");
    db.execute("UPDATE rooms SET confirmed=1", [])?;
    assert_eq!(receive(&db, "c", "5", group("5", "/oc inbox")), "accepted");
    assert!(list(&db, "SELECT * FROM outbox")?.is_empty());
    db.execute("INSERT INTO room_tasks VALUES('c',1)", [])?;
    assert_eq!(
        receive(&db, "c", "6", group("6", "/oc new private")),
        "forbidden"
    );
    assert!(list(&db, "SELECT * FROM requests")?.is_empty());
    let mut wrong = group("7", "/oc inbox");
    wrong["route"]["chatId"] = json!("another");
    assert_eq!(receive(&db, "c", "7", wrong), "not_bound");
    assert_eq!(
        receive(&db, "c", "8", group("8", "/oc status T1")),
        "accepted"
    );
    assert_eq!(
        receive(&db, "c", "9", group("8", "/oc status T1")),
        "duplicate"
    );
    assert!(channel::next(&db, &store, "c", 128, true, false)?.is_none());
    let msg = channel::next(&db, &store, "c", 128, true, true)?.unwrap();
    assert_eq!(msg["body"]["route"]["chatId"], "room1");
    assert_eq!(msg["body"]["text"], "T1 · 本轮已结束");
    assert!(msg["body"].get("actions").is_none());
    db.execute("DELETE FROM outbox", [])?;
    rooms::notify(&db, 1)?;
    protocol::notify(&db, 1, "private")?;
    assert_eq!(list(&db, "SELECT * FROM outbox")?.len(), 2);
    db.execute("DELETE FROM room_tasks", [])?;
    let msg = channel::next(&db, &store, "c", 128, true, true)?.unwrap();
    assert_eq!(msg["body"]["route"]["chatType"], "direct");
    assert_eq!(msg["body"]["text"], "private");
    db.execute_batch("INSERT INTO room_tasks VALUES('c',1); DELETE FROM outbox;")?;
    rooms::notify(&db, 1)?;
    db.execute("DELETE FROM grants", [])?;
    assert!(list(&db, "SELECT * FROM outbox")?.is_empty());
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn knowledge_needs_review_respects_scope_and_manual_overrides() -> Result<()> {
    let (db, store, root) = project()?;
    let scope = Scope::Repo("r".into());
    let recall = || knowledge::recall(&db, &store, &scope);
    knowledge::collect(&db, &store, 1, "架构：第一版")?;
    assert!(recall()?.is_empty());
    knowledge::review(&db, &store, 1, true)?;
    assert!(recall()?.contains("第一版"));
    assert!(knowledge::recall(&db, &store, &Scope::Repo("other".into()))?.is_empty());
    knowledge::collect(&db, &store, 1, "架构：第二版")?;
    knowledge::review(&db, &store, 2, true)?;
    assert!(!recall()?.contains("第一版") && recall()?.contains("第二版"));
    assert_eq!(
        list(&db, "SELECT id FROM knowledge WHERE state='superseded'")?.len(),
        1
    );
    db.execute(
        "INSERT INTO memory(scope,name,value,updated) VALUES(?,'架构','手工',0)",
        [serde_json::to_string(&scope)?],
    )?;
    assert!(recall()?.is_empty());
    db.execute("DELETE FROM memory", [])?;
    knowledge::review(&db, &store, 2, false)?;
    assert!(recall()?.is_empty());
    store.write(|d| {
        d.sessions.clear();
        Ok(())
    })?;
    knowledge::prune(&db, &store)?;
    assert!(list(&db, "SELECT * FROM knowledge")?.is_empty());
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn migrate_v1_without_dropping_user_preferences() -> Result<()> {
    let db = Db::open_in_memory()?;
    db.execute_batch(
        include_str!("schema.sql")
            .split("-- Additive migration")
            .next()
            .unwrap(),
    )?;
    db.execute_batch(
        "INSERT INTO memory VALUES(1,'','lang','zh',0); PRAGMA user_version=1; COMMIT;",
    )?;
    let db = initialize(db)?;
    assert_eq!(list(&db, "SELECT value FROM memory")?[0]["value"], "zh");
    assert!(!resident::enabled(&db)?);
    assert!(list(&db, "PRAGMA foreign_key_check")?.is_empty());
    Ok(())
}

#[test]
fn ten_workspace_deliveries_across_restart_create_once() -> Result<()> {
    let (db, store, root) = project()?;
    crate::git::git(&root, &["init", "-b", "main"])?;
    let mut bot = Bot::open(&root);
    *bot.db.get_mut() = Ok(db);
    for i in 0..10 {
        if i == 5 {
            let db = std::mem::replace(bot.db.get_mut(), Err("restarting".into())).unwrap();
            *bot.db.get_mut() = Ok(initialize(db)?);
        }
        bot.with(|db| {
            assert_eq!(
                receive(
                    db,
                    "c",
                    &format!("e{i}"),
                    input("stable", "/oc workspace demo")
                ),
                if i == 0 { "accepted" } else { "duplicate" }
            );
            Ok(())
        })?;
        if i == 0 || i == 9 {
            let input = serde_json::from_value(
                json!({"name":"demo","items":[{"repoId":"r","existing":root,"branch":"","createBranch":false}]}),
            )?;
            let result = changes::create_workspace(&bot, &store, 1, input);
            if i == 0 {
                result?;
            } else {
                assert!(result.is_err());
            }
        }
    }
    assert_eq!(store.read(|d| d.workspaces.len()), 1);
    std::fs::remove_dir_all(root)?;
    Ok(())
}
