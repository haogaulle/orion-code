//! Handoff and execution candidates remain inert until reviewed.
use super::*;
use sha2::{Digest, Sha256};

fn extract(note: &str) -> Vec<(String, String)> {
    let mut items = vec![];
    for line in note.lines().take(80) {
        let line = line.trim().trim_start_matches(['-', '*', ' ']);
        let lower = line.to_lowercase();
        if line.chars().count() > 420
            || [
                "token",
                "secret",
                "password",
                "api_key",
                "apikey",
                "api key",
                "private key",
                "密钥",
                "密码",
                "凭据",
                "口令",
                "sk-",
                "bearer ",
                "http://",
                "https://",
            ]
            .iter()
            .any(|k| lower.contains(k))
        {
            continue;
        }
        let Some((key, value)) = line.split_once(['：', ':', '=']) else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if field(key, 48).is_err() || field(value, 360).is_err() {
            continue;
        }
        if [
            "决策",
            "约定",
            "规范",
            "偏好",
            "项目",
            "决策",
            "经验",
            "测试",
            "构建",
            "依赖",
            "架构",
            "包管理",
            "规则",
            "发布",
            "decision",
            "convention",
            "build",
            "test",
        ]
        .iter()
        .any(|k| key.to_lowercase().starts_with(k))
        {
            items.push((key.to_owned(), value.to_owned()));
        }
        if items.len() == 6 {
            break;
        }
    }
    items
}

fn scope_key(store: &Store, scope: &Scope) -> Result<String> {
    let mut dirs = agent::scope_targets(store, scope)
        .into_iter()
        .map(|t| (t.git_path, t.work_path))
        .collect::<Vec<_>>();
    dirs.sort();
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(scope, dirs))?)
    ))
}

pub(super) fn collect(db: &Db, store: &Store, task: i64, note: &str) -> Result<()> {
    db.execute(
        "DELETE FROM knowledge WHERE task=? AND state='pending'",
        [task],
    )?;
    suggest(db, store, task, note)
}

pub(super) fn suggest(db: &Db, store: &Store, task: i64, note: &str) -> Result<()> {
    let sid: String = db.query_row("SELECT sid FROM tasks WHERE id=?", [task], |r| r.get(0))?;
    let Some(m) = store.read(|d| d.sessions.iter().find(|s| s.id == sid).cloned()) else {
        return Ok(());
    };
    if matches!(m.scope, Scope::Worktree(_)) || !m.extra_scopes.is_empty() {
        return Ok(());
    }
    let scope = serde_json::to_string(&m.scope)?;
    let fingerprint = scope_key(store, &m.scope)?;
    for (name, value) in extract(note) {
        if db.query_row("SELECT EXISTS(SELECT 1 FROM knowledge WHERE context=? AND name=? AND value=? AND (state='pending' OR state='active'))",params![fingerprint,name,value], |r|r.get::<_,bool>(0))? {continue;}
        let source = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(&sid, &name, &value, &fingerprint))?)
        );
        db.execute("INSERT OR IGNORE INTO knowledge(task,sid,scope,name,value,at,source,context) VALUES(?,?,?,?,?,?,?,?)",params![task,sid,scope,name,value,now_ms(),source,fingerprint])?;
    }
    Ok(())
}

pub(super) fn review(db: &Db, store: &Store, id: i64, accept: bool) -> Result<()> {
    if !accept {
        db.execute("DELETE FROM knowledge WHERE id=?", [id])?;
        return Ok(());
    }
    let (scope, name, sid, context) = db
        .query_row(
            "SELECT scope,name,sid,context FROM knowledge WHERE id=? AND (state='pending' OR (state='active' AND at<=?))",
            params![id,now_ms()-TTL],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?
        .ok_or("候选已处理")?;
    let project: Scope = serde_json::from_str(&scope)?;
    if !store.read(|d| {
        d.sessions
            .iter()
            .any(|m| m.id == sid && m.scope == project && m.extra_scopes.is_empty())
    }) || scope_key(store, &project)? != context
    {
        bail!("来源会话或项目范围已变化")
    }
    db.execute(
        "UPDATE knowledge SET state='superseded' WHERE scope=? AND name=? AND state='active'",
        params![scope, name],
    )?;
    db.execute(
        "UPDATE knowledge SET state='active',at=? WHERE id=?",
        params![now_ms(), id],
    )?;
    Ok(())
}

pub(super) fn prune(db: &Db, store: &Store) -> Result<()> {
    let mut stmt = db.prepare("SELECT DISTINCT sid FROM knowledge")?;
    let sids = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if sids.is_empty() {
        return Ok(());
    }
    let valid = store.read(|d| {
        d.sessions
            .iter()
            .filter(|s| s.extra_scopes.is_empty())
            .map(|s| s.id.clone())
            .collect::<std::collections::HashSet<_>>()
    });
    for sid in sids {
        if !valid.contains(&sid) {
            db.execute("DELETE FROM knowledge WHERE sid=?", [sid])?;
        }
    }
    Ok(())
}

pub(super) fn recall(db: &Db, store: &Store, scope: &Scope) -> Result<String> {
    relevant(db, store, scope, "")
}
pub(super) fn relevant(db: &Db, store: &Store, scope: &Scope, goal: &str) -> Result<String> {
    prune(db, store)?;
    let mut stmt=db.prepare("SELECT k.name,k.value,k.task FROM knowledge k
        WHERE k.scope=? AND k.context=? AND k.state='active' AND k.at>? AND NOT EXISTS
        (SELECT 1 FROM memory m WHERE m.scope=k.scope AND m.name=k.name) ORDER BY k.at DESC,k.id DESC")?;
    let rows = stmt.query_map(
        params![
            serde_json::to_string(scope)?,
            scope_key(store, scope)?,
            now_ms() - TTL
        ],
        |r| {
            Ok(format!(
                "• {} = {}（T{}）\n",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?
            ))
        },
    )?;
    let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    if !goal.is_empty() {
        rank(&mut rows, goal);
    }
    Ok(rows
        .into_iter()
        .take(8)
        .collect::<String>()
        .chars()
        .take(1600)
        .collect())
}

#[test]
fn bounded_extraction_keeps_decisions_only() {
    let candidates = extract("架构：单写者\n构建: npm run build\n项目密钥：token123\n备注：不入库");
    assert_eq!(
        candidates,
        vec![
            ("架构".into(), "单写者".into()),
            ("构建".into(), "npm run build".into())
        ]
    );
}

pub(super) const TTL: i64 = 90 * 86_400_000i64;

// Local sparse term vectors. Concepts bridge Chinese instructions and English tooling.
fn terms(text: &str) -> std::collections::HashSet<String> {
    let text = text.to_lowercase();
    let mut terms = std::collections::HashSet::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        let chars: Vec<_> = word.chars().collect();
        for pair in chars.windows(2) {
            terms.insert(pair.iter().collect::<String>());
        }
        for token in word
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| t.len() > 1)
        {
            terms.insert(token.to_owned());
        }
    }
    for group in [
        &[
            "登录", "登陆", "鉴权", "认证", "login", "sign in", "auth", "oauth",
        ][..],
        &[
            "数据库",
            "持久化",
            "存储",
            "sqlite",
            "database",
            "postgres",
            "mysql",
        ],
        &["测试", "回归", "验证", "test", "vitest", "pytest", "jest"],
        &["构建", "编译", "打包", "build", "compile", "bundle"],
        &["发布", "上线", "部署", "deploy", "release"],
        &["界面", "前端", "样式", "frontend", "css", "布局"],
        &["并发", "调度", "队列", "scheduler", "queue"],
        &["依赖", "包管理", "npm", "pnpm", "yarn", "dependency"],
    ] {
        if group.iter().any(|term| text.contains(term)) {
            terms.insert(format!("#{}", group[0]));
        }
    }
    terms
}

fn rank(rows: &mut [String], goal: &str) {
    let query = terms(&goal.chars().take(1500).collect::<String>());
    let mut freq = std::collections::HashMap::new();
    let docs: Vec<_> = rows
        .iter()
        .map(|s| terms(s.rsplit_once("（T").map_or(s.as_str(), |x| x.0)))
        .collect();
    for doc in &docs {
        for t in doc {
            *freq.entry(t).or_insert(0usize) += 1;
        }
    }
    // Query norm is constant. Keep recency order on ties and for unrelated defaults.
    let scores: Vec<_> = docs
        .iter()
        .map(|doc| {
            let (mut dot, mut norm) = (0.0, 0.0);
            for t in doc {
                let w = (1.0 + ((docs.len() + 1) as f64 / (freq[t] + 1) as f64).ln()).powi(2)
                    * if t.starts_with('#') { 4.0 } else { 1.0 };
                if query.contains(t) {
                    dot += w;
                }
                norm += w;
            }
            dot / norm.max(1.0).sqrt()
        })
        .collect();
    let mut order: Vec<_> = (0..rows.len()).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    let mut original: Vec<_> = rows.iter_mut().map(std::mem::take).collect();
    for (row, i) in rows.iter_mut().zip(order) {
        *row = std::mem::take(&mut original[i]);
    }
}
#[test]
fn bilingual_recall_reaches_old_facts() {
    let mut rows = vec!["发布：容器".to_owned(); 100];
    rows.push("约定：OAuth".into());
    rank(&mut rows, "修复登录");
    assert!(rows[0].contains("OAuth"));
}
