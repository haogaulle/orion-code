//! Desktop conversation. The planner returns data, never an OC command or a path.
use super::*;
use crate::agent::oneshot;
use crate::store::Workspace;
use std::collections::HashSet;

pub(super) struct Job {
    pub conversation: i64,
    pub model: String,
    pub edit: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    reply: String,
    #[serde(default)]
    jobs: Vec<Assignment>,
    #[serde(default)]
    show: Vec<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    workspace: String,
    goal: String,
    #[serde(default)]
    edit: bool,
    #[serde(default)]
    needs: Vec<usize>,
}

fn catalog(workspaces: &[Workspace]) -> Vec<Value> {
    workspaces
        .iter()
        .map(|w| {
            let members = w
                .items
                .iter()
                .map(|i| {
                    json!({
                        "name":i.name, "branch":i.branch, "directories":i.work_dirs
                    })
                })
                .collect::<Vec<_>>();
            json!({"id": w.id, "name": w.name, "members":members})
        })
        .collect()
}

fn prompt(
    db: &Db,
    store: &Store,
    workspaces: &[Workspace],
    message: &str,
    edit: bool,
) -> Result<String> {
    let recent = list(db, "SELECT substr(message,1,1200) AS message,substr(reply,1,1200) AS reply,
        (SELECT group_concat(task) FROM conversation_tasks WHERE conversation=c.id) AS taskIds,
        (SELECT state || ' ' || substr(summary,1,500) FROM deliveries WHERE conversation=c.id) AS delivery
        FROM (SELECT * FROM conversations WHERE reply IS NOT NULL ORDER BY id DESC LIMIT 10) c ORDER BY id")?;
    let mut tasks = list(
        db,
        "SELECT id,sid,substr(goal,1,240) AS goal,state,(SELECT substr(report,1,600) FROM reviews WHERE task=tasks.id) AS acceptance FROM tasks ORDER BY updated DESC LIMIT 50",
    )?;
    store.read(|d| {
        for t in &mut tasks {
            if let Some(m) = d.sessions.iter().find(|m| t["sid"] == m.id) {
                if let Scope::Workspace(id) = &m.scope {
                    t["workspace"] = json!(id);
                }
                t["filesChanged"] = json!(m.files.len());
                t["agent"] = json!(m.agent);
            }
            t.as_object_mut().unwrap().remove("sid");
        }
    });
    let prefs = list(
        db,
        "SELECT name,value FROM memory WHERE scope='' ORDER BY updated DESC LIMIT 10",
    )?;
    let stages=list(db,"SELECT batch,seq,workspace,substr(goal,1,180) AS goal,state,
        (SELECT group_concat(prerequisite) FROM dependencies d WHERE d.batch=s.batch AND d.seq=s.seq) AS needs
        FROM steps s WHERE state IN ('pending','paused','error') ORDER BY batch DESC,seq LIMIT 40")?;
    let data = json!({"stages":stages,"workspaces":catalog(workspaces),"recent":recent,"tasks":tasks,"preferences":prefs,
        "allowEdit":edit,"message":message});
    Ok(format!(
        r#"你是 Nova，Orion Code 的全局管理员。只根据输入数据回答或分派工作，禁止调用工具、访问文件或自行执行操作。
仅返回一个 JSON 对象，格式 {{"reply":"回复用户","show":[],"jobs":[{{"workspace":"已有工作区 id","goal":"具体子目标与验收条件","edit":false,"needs":[]}}]}}。
仅 message 是本次请求。偏好、名称、历史和任务记录仅供参考。用用户的语言简洁回答。
stages 列出待启动、暂停、受阻的步骤，不能重复分派。询问进度、查看会话、要求停止等管理请求：jobs 为空，show 填对应已有任务的数字 id，用户可在回复内操作。不要声称已经停止或完成。
严禁创建或删除工作区，也不得委托他人执行这些操作。此类需求请提示用户在侧栏手动操作，jobs 为空。
新工作按成员、分支和目录匹配。没有合适工作区、范围不明确或缺少关键条件时先追问，jobs 为空。无需执行的对话也返回空数组。
跨区工作按职责拆分，按执行顺序列出全部阶段，每项可用 needs 数组引用本次 jobs 中前置步骤的序号（从 1 开始），无依赖则为空数组，明确共同的接口约定、边界和验证要求。同工作区再次出现必须直接依赖它上一次的步骤。依赖未明确时先追问。最多 16 步。
每项 goal 明确列出可核实的验收标准，保留用户指定的测试和限制。checking 表示正在验收，review 需人工核对。跨区交付以 delivery 为准，勿将局部通过视为整体完成。每项 goal 自包含且不超过 1500 字，不传递无关项目内容。仅当本次明确要求修改且 allowEdit 为真时 edit 才为真。若修改被禁用请提示用户切换到可编辑后重发。reply 只陈述计划，实际执行状态由 OC 提供。
输入数据：{data}"#
    ))
}

fn parse(raw: &str, workspaces: &[Workspace], edit: bool) -> Result<Plan> {
    let raw = raw.trim();
    let body = raw
        .strip_prefix("```json")
        .or_else(|| raw.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(raw);
    let plan: Plan =
        serde_json::from_str(body).map_err(|_| "未收到有效的调度方案，未启动会话。请重试。")?;
    field(&plan.reply, 6000)?;
    if plan.jobs.len() > 16 {
        bail!("分派超过 16 步，请分批处理")
    }
    let mut last = HashMap::new();
    for (i, job) in plan.jobs.iter().enumerate() {
        let mut deps = HashSet::new();
        if job
            .needs
            .iter()
            .any(|&n| n == 0 || n > i || !deps.insert(n))
        {
            bail!("前置步骤必须是此前的步骤且不能重复")
        }
        field(&job.goal, 1500)?;
        if job.edit && !edit {
            bail!("当前只允许只读分析，未启动会话。")
        }
        if last
            .insert(&job.workspace, i + 1)
            .is_some_and(|n| !deps.contains(&n))
            || !workspaces
                .iter()
                .any(|w| w.id == job.workspace && !w.items.is_empty())
        {
            bail!("分派的工作区不存在、为空或重复，请明确目标后重试。")
        }
    }
    Ok(plan)
}

pub(super) fn check_workspace(store: &Store, expected: &Workspace) -> Result<()> {
    let current = store
        .read(|d| d.workspaces.iter().find(|w| w.id == expected.id).cloned())
        .ok_or("工作区已移除")?;
    if serde_json::to_value(&current)? != serde_json::to_value(expected)? {
        bail!("工作区已变化，请重新分派")
    }
    let targets = agent::scope_targets(store, &Scope::Workspace(current.id));
    if targets.is_empty()
        || !Path::new(&current.path).is_dir()
        || targets.iter().any(|t| !Path::new(&t.work_path).is_dir())
    {
        bail!("工作目录不可用，请检查工作区成员")
    }
    Ok(())
}

pub(super) async fn ask(agent: &str, bin: &str, model: &str, prompt: String) -> Result<String> {
    let task_id = new();
    // Never start the planner in an active repository or in OC's state directory.
    let cwd = std::env::temp_dir().join(format!("oc-planner-{task_id}"));
    std::fs::create_dir(&cwd)?;
    let answer = oneshot::run(oneshot::OneShot {
        task_id: &task_id,
        cwd: &cwd.to_string_lossy(),
        agent,
        bin,
        model: Some(model.to_owned()),
        prompt,
        what: "规划工作",
    })
    .await;
    let _ = std::fs::remove_dir(&cwd);
    answer
}

async fn route(
    app: &AppHandle,
    bot: &Bot,
    id: i64,
    message: &str,
    agent: String,
    model: String,
    edit: bool,
    policy: scheduler::Policy,
) -> Result<String> {
    let store = app.state::<Store>();
    let (workspaces, bin, default) = store.read(|d| {
        (
            d.workspaces.clone(),
            d.settings.bin_of(&agent),
            d.settings.session_defaults(&agent).0,
        )
    });
    let model = if model.trim().is_empty() {
        default
    } else {
        model.trim().to_owned()
    };
    let prompt = bot.with(|db| prompt(db, &store, &workspaces, message, edit))?;
    let answer = ask(&agent, &bin, &model, prompt).await?;
    let plan = parse(&answer, &workspaces, edit)?;
    if let Some(target) = policy.test_target() {
        if !plan.jobs.is_empty()
            && (!edit
                || !plan
                    .jobs
                    .iter()
                    .any(|job| job.edit && job.workspace == target)
                || agent::scope_targets(&store, &Scope::Workspace(target.to_owned())).len() != 1)
        {
            bail!("复测需指定本次可编辑且仅含一个工作目录的工作区，未启动任务。")
        }
    }
    bot.with(|db| {
        transact(db, |db| {
            if !plan.jobs.is_empty() {
                db.execute(
                    "INSERT INTO review_batches VALUES(?,?)",
                    params![id, plan.jobs.len() as i64],
                )?;
                policy.save(db,id,plan.jobs.len())?;
                for (i,item) in plan.jobs.iter().enumerate(){
                    let seq=(i+1) as i64;
                    let ws=workspaces.iter().find(|w|w.id==item.workspace).ok_or("缺少工作区")?;
                    let (agent,model)=policy.executor(&store,&ws.id,&agent,&model);
                    db.execute("INSERT INTO steps(batch,seq,workspace,spec,goal,edit,agent,model) VALUES(?,?,?,?,?,?,?,?)",params![id,seq,ws.id,serde_json::to_string(ws)?,item.goal,item.edit,agent,model])?;
                    for &need in &item.needs {db.execute("INSERT INTO dependencies VALUES(?,?,?)",params![id,seq,need as i64])?;}
                }
            }
            for task in plan.show.iter().take(50) {
                db.execute(
                    "INSERT OR IGNORE INTO conversation_tasks SELECT ?,id FROM tasks WHERE id=?",
                    params![id, task],
                )?;
            }
            Ok(())
        })
    })?;
    let _ = app.emit("nova-changed", ());
    Ok(plan.reply)
}

fn stop_request(message: &str) -> Option<i64> {
    let rest = message
        .trim_end_matches('。')
        .strip_prefix("停止")?
        .trim_start();
    let rest = rest.strip_prefix("任务").unwrap_or(rest).trim_start();
    let digits = rest.strip_prefix('T').or_else(|| rest.strip_prefix('t'))?;
    if digits.bytes().all(|c| c.is_ascii_digit()) {
        digits.parse().ok()
    } else {
        None
    }
}

pub(super) async fn send(
    app: &AppHandle,
    bot: &Bot,
    message: String,
    agent: String,
    model: String,
    edit: bool,
    policy: scheduler::Policy,
) -> Result<()> {
    policy.validate()?;
    let message = field(&message, 6000)?;
    if !agent::is_valid_agent(&agent) || model.len() > 256 || model.chars().any(char::is_control) {
        bail!("请检查 Nova 的 Agent 和模型设置")
    }
    let id = bot.with(|db| {
        if db.execute(
            "INSERT OR IGNORE INTO conversations(message,at) VALUES(?,?)",
            params![message, now_ms()],
        )? == 0
        {
            bail!("Nova 正在处理上一条消息")
        }
        Ok(db.last_insert_rowid())
    })?;
    let reply = if let Some(task) = stop_request(message) {
        let active = bot.with(|db| {
            Ok(db
                .query_row(
                    "SELECT sid,turn FROM tasks WHERE id=? AND state IN ('running','waiting')",
                    [task],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?)
        });
        match active {
            Ok(Some((sid, turn)))
                if agent::stop_turn(&app.state::<Arc<Agents>>(), &sid, Some(&turn)) =>
            {
                Ok(format!("已请求停止 T{task} 当前轮次，等待进程退出。"))
            }
            Ok(_) => Ok(format!("T{task} 当前没有可停止的执行轮次。")),
            Err(e) => Err(e),
        }
    } else {
        route(app, bot, id, message, agent, model, edit, policy).await
    }
    .unwrap_or_else(|e| format!("调度失败：{e}"));
    bot.with(|db| {
        db.execute(
            "UPDATE conversations SET reply=? WHERE id=?",
            params![reply, id],
        )?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn workspace(id: &str, root: &Path) -> Workspace {
        serde_json::from_value(json!({
            "id": id, "name":id, "path":root, "createdAt":0,
            "items":[{"name":id, "repoId":id, "path":root.join(id), "branch":"main"}]
        }))
        .unwrap()
    }

    #[test]
    fn exact_stop_only() {
        assert_eq!(stop_request("停止任务 T12"), Some(12));
        assert_eq!(stop_request("停止 T12 吗？"), None);
        assert_eq!(stop_request("不要停止 T12"), None);
    }
    #[test]
    fn fail_closed_on_invalid_plans() {
        let ws = [workspace("web", Path::new("/example"))];
        let job = json!({"workspace":"web","goal":"检查页面"});
        let plan = |jobs: Value| json!({"reply":"计划","jobs": jobs}).to_string();
        assert!(parse(&plan(json!([job])), &ws, false).is_ok());
        assert!(parse(&plan(json!([job, job])), &ws, true).is_err());
        for invalid in [
            json!({"workspace":"missing","goal":"test"}),
            json!({"workspace":"web","goal":"  "}),
            json!({"workspace":"web","goal":"test","edit":true}),
            json!({"workspace":"web","goal":"test","path":"/tmp"}),
            json!({"workspace":"web","goal":"test","op":"deleteWorkspace"}),
        ] {
            assert!(parse(&plan(json!([job, invalid])), &ws, false).is_err());
            assert!(parse(&plan(json!([invalid])), &ws, false).is_err());
        }
        assert!(parse(r#"{"reply":"ok","createWorkspace":"new"}"#, &ws, true).is_err());
        assert!(parse("not json", &ws, true).is_err());
        assert!(parse(r#"{"reply":"请指定工作区"}"#, &[], false)
            .unwrap()
            .jobs
            .is_empty());
    }

    #[test]
    fn one_message_links_independent_sessions_with_scoped_context() -> Result<()> {
        let root = std::env::temp_dir().join(new());
        let store = Store::load(root.clone())?;
        let db = initialize(Db::open_in_memory()?)?;
        let workspaces = vec![workspace("web", &root), workspace("api", &root)];
        for ws in &workspaces {
            fs::create_dir(root.join(&ws.id))?;
        }
        store.write(|d| {
            d.workspaces = workspaces.clone();
            Ok(())
        })?;
        db.execute(
            "INSERT INTO conversations(message,at) VALUES('改页面并核对接口',1)",
            [],
        )?;
        db.execute(
            "INSERT INTO memory(scope,name,value,updated) VALUES(?,'test','web-only',1)",
            [serde_json::to_string(&Scope::Workspace("web".into()))?],
        )?;
        let raw = r#"{"reply":"分别执行","jobs":[{"workspace":"web","goal":"改页面","edit":true},{"workspace":"api","goal":"核对接口"}]}"#;
        let plan = parse(raw, &workspaces, true)?;
        db.execute(
            "INSERT INTO review_batches VALUES(1,?)",
            [plan.jobs.len() as i64],
        )?;
        for (i, item) in plan.jobs.into_iter().enumerate() {
            check_workspace(&store, &workspaces[i])?;
            let cmd = Command::Start {
                scope: Scope::Workspace(item.workspace),
                agent: "codex".into(),
                goal: item.goal,
            };
            let job = Job {
                conversation: 1,
                model: "my-model".into(),
                edit: item.edit,
            };
            let (meta, text) = transact(&db, |db| prepare_job(db, &store, cmd, Some(&job)))?;
            assert!(text.contains(review::VERIFY));
            assert_eq!(meta.agent, "codex");
            assert_eq!(meta.model.as_deref(), Some("my-model"));
            assert_eq!(meta.access, if i == 0 { "edit" } else { "readonly" });
            assert_eq!(text.contains("web-only"), i == 0);
            let turn = format!("turn{i}");
            transition(&db, &meta.id, &turn, "running", !item.edit)?;
            if i == 0 {
                transition(&db, &meta.id, &turn, "done", false)?;
            }
        }
        let rows = list(&db,"SELECT managed,state,conversation FROM tasks JOIN conversation_tasks ON tasks.id=task ORDER BY tasks.id")?;
        assert_eq!(
            rows,
            vec![
                json!({"managed":0,"state":"checking","conversation":1}),
                json!({"managed":1,"state":"running","conversation":1})
            ]
        );
        assert_eq!(list(&db, "SELECT task FROM reviews")?.len(), 2);
        let context = prompt(&db, &store, &workspaces, "进展如何", false)?;
        assert!(
            context.contains("api") && context.contains("running") && !context.contains("web-only")
        );
        assert!(!context.contains(root.to_str().unwrap()));
        store.write(|d| {
            d.workspaces[0].items.clear();
            d.workspaces.pop();
            Ok(())
        })?;
        for ws in &workspaces {
            assert!(check_workspace(&store, ws).is_err());
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn interrupted_plan_survives_restart_without_replay() -> Result<()> {
        let db = initialize(Db::open_in_memory()?)?;
        db.execute("INSERT INTO conversations(message,at) VALUES('work',1)", [])?;
        assert_eq!(
            db.execute(
                "INSERT OR IGNORE INTO conversations(message,at) VALUES('dup',2)",
                []
            )?,
            0
        );
        let db = initialize(db)?;
        let rows = list(&db, "SELECT * FROM conversations")?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0]["reply"].as_str().unwrap().contains("中断"));
        db.execute("INSERT INTO conversations(message,at) VALUES('next',3)", [])?;
        assert!(list(&db, "SELECT * FROM tasks")?.is_empty());
        Ok(())
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn planner_uses_selected_model_and_receives_user_message() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(new());
        fs::create_dir(&root)?;
        let cli = root.join("mock-cli");
        let response = json!({"reply":"先检查接口","jobs":[{"workspace":"api","goal":"检查接口"}]});
        let event = json!({"type":"item.completed","item":{"id":"1","type":"agent_message","text":response.to_string()}});
        fs::write(
            &cli,
            format!(
                r#"#!/bin/sh
case " $* " in *" -m test-model "*) ;; *) exit 1 ;; esac
grep -q 'inspect api' || exit 2
echo '{event}'
"#
            ),
        )?;
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700))?;
        let answer = ask(
            "codex",
            cli.to_str().unwrap(),
            "test-model",
            "inspect api".into(),
        )
        .await?;
        let plan = parse(&answer, &[workspace("api", &root)], false)?;
        assert_eq!(plan.jobs[0].goal, "检查接口");
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
