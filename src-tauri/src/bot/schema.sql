PRAGMA foreign_keys=ON;
PRAGMA secure_delete=ON;
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS tasks (
 id INTEGER PRIMARY KEY AUTOINCREMENT, sid TEXT UNIQUE NOT NULL, goal TEXT NOT NULL,
 note TEXT NOT NULL DEFAULT '', state TEXT NOT NULL, turn TEXT NOT NULL DEFAULT '',
 updated INTEGER NOT NULL, managed INTEGER NOT NULL DEFAULT 0, roots TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS history (
 task INTEGER REFERENCES tasks ON DELETE CASCADE, turn TEXT PRIMARY KEY,
 sid TEXT NOT NULL, state TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS memory (
 id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, name TEXT NOT NULL,
 value TEXT NOT NULL, updated INTEGER NOT NULL, UNIQUE(scope,name)
);
CREATE TABLE IF NOT EXISTS installs (
 id TEXT PRIMARY KEY, exe TEXT NOT NULL, script TEXT NOT NULL, code TEXT, expires INTEGER,
 peer TEXT, approved INTEGER NOT NULL DEFAULT 0, focus INTEGER REFERENCES tasks ON DELETE SET NULL, focused INTEGER
);
CREATE TABLE IF NOT EXISTS grants (
 channel TEXT REFERENCES installs ON DELETE CASCADE, task INTEGER REFERENCES tasks ON DELETE CASCADE,
 PRIMARY KEY(channel,task)
);
CREATE TABLE IF NOT EXISTS questions (
 id INTEGER PRIMARY KEY AUTOINCREMENT, task INTEGER REFERENCES tasks ON DELETE CASCADE,
 turn TEXT NOT NULL, request TEXT NOT NULL, content TEXT NOT NULL, UNIQUE(task,turn,request)
);
CREATE TABLE IF NOT EXISTS buttons (
 handle TEXT PRIMARY KEY, channel TEXT REFERENCES installs ON DELETE CASCADE,
 question INTEGER REFERENCES questions ON DELETE CASCADE, choice INTEGER NOT NULL,
 delivery TEXT NOT NULL, message TEXT, expires INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS inbox (
 channel TEXT REFERENCES installs ON DELETE CASCADE, event TEXT, message TEXT, at INTEGER NOT NULL,
 PRIMARY KEY(channel,event), UNIQUE(channel,message)
);
CREATE TABLE IF NOT EXISTS outbox (
 id TEXT PRIMARY KEY, channel TEXT REFERENCES installs ON DELETE CASCADE,
 task INTEGER REFERENCES tasks ON DELETE CASCADE, text TEXT NOT NULL, at INTEGER NOT NULL,
 state TEXT NOT NULL DEFAULT 'ready', attempt INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS offers (
 delivery TEXT PRIMARY KEY REFERENCES outbox ON DELETE CASCADE,
 question INTEGER REFERENCES questions ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS requests (
 id INTEGER PRIMARY KEY AUTOINCREMENT, channel TEXT REFERENCES installs ON DELETE CASCADE,
 task INTEGER REFERENCES tasks ON DELETE CASCADE, prompt TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS drop_question_notices BEFORE DELETE ON questions
BEGIN
 DELETE FROM outbox WHERE id IN (SELECT delivery FROM offers WHERE question=OLD.id);
END;
CREATE TRIGGER IF NOT EXISTS drop_grant_buttons BEFORE DELETE ON grants
BEGIN
 DELETE FROM buttons WHERE channel=OLD.channel AND question IN (SELECT id FROM questions WHERE task=OLD.task);
END;
CREATE INDEX IF NOT EXISTS waiting ON outbox(channel,state,at);
UPDATE tasks SET state='interrupted' WHERE state IN ('running','waiting','starting');
UPDATE history SET state='interrupted' WHERE state='running';
UPDATE outbox SET state='unknown' WHERE state='sending';
DELETE FROM questions;
UPDATE installs SET code=NULL,expires=NULL,peer=NULL WHERE approved=0;
-- Additive migration. No credentials, patch contents or test logs are persisted.
CREATE TABLE IF NOT EXISTS branches (
 id INTEGER PRIMARY KEY AUTOINCREMENT, task INTEGER NOT NULL REFERENCES tasks ON DELETE CASCADE,
 repo TEXT NOT NULL, path TEXT NOT NULL UNIQUE, branch TEXT NOT NULL, base TEXT NOT NULL,
 common TEXT NOT NULL, source TEXT NOT NULL, identity TEXT NOT NULL, approved TEXT NOT NULL DEFAULT '', tested TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS operations (
 id TEXT PRIMARY KEY, task INTEGER NOT NULL REFERENCES tasks ON DELETE CASCADE,
 path TEXT NOT NULL, kind TEXT NOT NULL, fingerprint TEXT NOT NULL, state TEXT NOT NULL,
 summary TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS operations_by_task ON operations(task,at);
UPDATE operations SET state='interrupted',summary='进程中断，请核对 Git 状态，不自动重试' WHERE state='running';
CREATE TABLE IF NOT EXISTS settings (name TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS autoconnect (channel TEXT PRIMARY KEY REFERENCES installs ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS quiet (
 channel TEXT PRIMARY KEY REFERENCES installs ON DELETE CASCADE, start INTEGER NOT NULL, end INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS knowledge (
 id INTEGER PRIMARY KEY AUTOINCREMENT, task INTEGER NOT NULL REFERENCES tasks ON DELETE CASCADE,
 sid TEXT NOT NULL, scope TEXT NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL,
 state TEXT NOT NULL DEFAULT 'pending', at INTEGER NOT NULL, source TEXT NOT NULL, context TEXT NOT NULL,
 UNIQUE(task,source)
);
CREATE UNIQUE INDEX IF NOT EXISTS active_fact ON knowledge(scope,name) WHERE state='active';
CREATE TABLE IF NOT EXISTS workspace_requests (
 request INTEGER PRIMARY KEY REFERENCES requests ON DELETE CASCADE, state TEXT NOT NULL DEFAULT 'pending'
);
-- Retire legacy workspace proposals without treating them as ordinary IM jobs.
DELETE FROM requests WHERE id IN (SELECT request FROM workspace_requests);
DROP TABLE workspace_requests;
CREATE TABLE IF NOT EXISTS conversations (
 id INTEGER PRIMARY KEY AUTOINCREMENT, message TEXT NOT NULL, reply TEXT, at INTEGER NOT NULL
);
UPDATE conversations SET reply='上次调度已中断，请核对已启动的会话。' WHERE reply IS NULL;
CREATE UNIQUE INDEX IF NOT EXISTS one_pending ON conversations((1)) WHERE reply IS NULL;
CREATE TABLE IF NOT EXISTS conversation_tasks (
 conversation INTEGER NOT NULL REFERENCES conversations ON DELETE CASCADE,
 task INTEGER NOT NULL REFERENCES tasks ON DELETE CASCADE,
 PRIMARY KEY(conversation, task)
);
-- v5: discard queued room data before removing its routing metadata.
-- Older databases may not have every mapping table.
DROP VIEW IF EXISTS authorized_requests;
DROP VIEW IF EXISTS visible_room_tasks;
CREATE TABLE IF NOT EXISTS room_delivery (delivery TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS control_delivery (delivery TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS control_requests (request INTEGER PRIMARY KEY);
DELETE FROM outbox WHERE id IN (SELECT delivery FROM room_delivery UNION ALL SELECT delivery FROM control_delivery);
DELETE FROM requests WHERE id IN (SELECT request FROM control_requests);
DROP TABLE control_delivery;
DROP TABLE control_requests;
DROP TABLE IF EXISTS control_tasks;
DROP TABLE IF EXISTS control_rooms;
DROP TABLE room_delivery;
DROP TABLE IF EXISTS room_tasks;
DROP TABLE IF EXISTS rooms;
CREATE VIEW authorized_requests AS
 SELECT r.* FROM requests r JOIN installs i ON i.id=r.channel
 WHERE i.approved=1 AND (r.task IS NULL OR EXISTS
    (SELECT 1 FROM grants WHERE channel=r.channel AND task=r.task));
CREATE TABLE IF NOT EXISTS review_batches (
 conversation INTEGER PRIMARY KEY REFERENCES conversations ON DELETE CASCADE,
 expected INTEGER NOT NULL CHECK(expected>0)
);
CREATE TABLE IF NOT EXISTS reviews (
 task INTEGER PRIMARY KEY REFERENCES tasks ON DELETE CASCADE,
 conversation INTEGER NOT NULL REFERENCES review_batches ON DELETE CASCADE,
 agent TEXT NOT NULL, model TEXT, access TEXT NOT NULL,
 retries INTEGER NOT NULL DEFAULT 0 CHECK(retries BETWEEN 0 AND 2),
 report TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS deliveries (
 conversation INTEGER PRIMARY KEY REFERENCES review_batches ON DELETE CASCADE,
 state TEXT NOT NULL DEFAULT 'checking', summary TEXT NOT NULL DEFAULT ''
);
CREATE TRIGGER IF NOT EXISTS invalidate_delivery AFTER DELETE ON reviews
BEGIN
 DELETE FROM deliveries WHERE conversation=OLD.conversation;
END;
INSERT OR IGNORE INTO deliveries(conversation)
 SELECT b.conversation FROM review_batches b WHERE b.expected>1 AND b.expected=(
  SELECT count(*) FROM reviews r JOIN tasks t ON t.id=r.task
  WHERE r.conversation=b.conversation AND t.state='done' AND r.report<>'');
UPDATE deliveries SET state='review',summary='汇总验收已中断，请核对各项结果。' WHERE state='checking';
-- A manual follow-up, including IM handoff, ends the original authorization.
DROP TRIGGER IF EXISTS end_review;
CREATE TRIGGER end_review AFTER UPDATE OF turn,sid ON tasks
WHEN (NEW.turn<>OLD.turn AND (OLD.turn<>'' OR OLD.state<>'starting') AND NEW.sid=OLD.sid)
 OR (NEW.sid<>OLD.sid AND OLD.state<>'checking')
BEGIN
 DELETE FROM reviews WHERE task=NEW.id;
END;
-- Retain historical outcomes independently of live session/task references.
CREATE TABLE IF NOT EXISTS attempts (
 conversation INTEGER REFERENCES conversations ON DELETE CASCADE, task INTEGER, turn TEXT,
 sid TEXT, goal TEXT, outcome TEXT, report TEXT, at INTEGER,
 PRIMARY KEY(conversation,task,turn,outcome)
);
INSERT OR IGNORE INTO attempts
 SELECT conversation,task,turn,sid,goal,state,report,updated FROM reviews JOIN tasks ON task=id
 WHERE state IN ('done','review') AND report<>'';
CREATE TABLE IF NOT EXISTS conclusions (
 conversation INTEGER REFERENCES conversations ON DELETE CASCADE, revision INTEGER, state TEXT, summary TEXT, at INTEGER,
 PRIMARY KEY(conversation,revision)
);
INSERT OR IGNORE INTO conclusions SELECT conversation,1,state,summary,CAST(strftime('%s','now') AS INTEGER)*1000
 FROM deliveries WHERE state IN ('done','review') AND summary<>'';
CREATE TRIGGER IF NOT EXISTS save_delivery AFTER UPDATE OF state ON deliveries
 WHEN NEW.state IN ('done','review') AND OLD.state='checking' BEGIN
 INSERT INTO conclusions SELECT NEW.conversation,coalesce(max(revision),0)+1,NEW.state,NEW.summary,CAST(strftime('%s','now') AS INTEGER)*1000
 FROM conclusions WHERE conversation=NEW.conversation;
END;
CREATE TABLE IF NOT EXISTS steps (
 batch INTEGER REFERENCES review_batches ON DELETE CASCADE, seq INTEGER, workspace TEXT, spec TEXT,
 goal TEXT, edit INTEGER, agent TEXT, model TEXT, task INTEGER UNIQUE,
 state TEXT DEFAULT 'pending', reason TEXT DEFAULT '', corrections INTEGER DEFAULT 0,
 PRIMARY KEY(batch,seq)
);
CREATE TABLE IF NOT EXISTS dependencies (
 batch INTEGER, seq INTEGER, prerequisite INTEGER CHECK(prerequisite<seq),
 PRIMARY KEY(batch,seq,prerequisite),
 FOREIGN KEY(batch,seq) REFERENCES steps ON DELETE CASCADE,
 FOREIGN KEY(batch,prerequisite) REFERENCES steps ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS policies (
 batch INTEGER PRIMARY KEY REFERENCES review_batches ON DELETE CASCADE,
 reviewer TEXT, model TEXT, parallel INTEGER, budget INTEGER, launches INTEGER DEFAULT 0
);
CREATE TABLE IF NOT EXISTS test_policies (
 batch INTEGER PRIMARY KEY REFERENCES policies ON DELETE CASCADE, workspace TEXT NOT NULL, preset TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS handoffs (
 task INTEGER PRIMARY KEY REFERENCES reviews ON DELETE CASCADE, contract TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS detach_step AFTER DELETE ON reviews BEGIN
 UPDATE steps SET state='detached', reason='原会话已移交或停止跟进' WHERE task=OLD.task;
END;
CREATE TABLE IF NOT EXISTS delayed (
 task INTEGER PRIMARY KEY REFERENCES reviews ON DELETE CASCADE, until_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS reminders (turn TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS resume_checks (task INTEGER PRIMARY KEY REFERENCES tasks ON DELETE CASCADE, turn TEXT);
INSERT OR REPLACE INTO resume_checks SELECT id,turn FROM tasks WHERE state='checking';
UPDATE steps SET state='paused',reason='重启后请核对现场再继续。'||reason WHERE state='pending' AND edit=1;
CREATE TRIGGER IF NOT EXISTS record_end AFTER UPDATE OF state ON tasks
 WHEN NEW.state IN ('failed','stopped','interrupted') AND OLD.state<>NEW.state BEGIN
 INSERT OR IGNORE INTO attempts SELECT conversation,task,NEW.turn,NEW.sid,NEW.goal,NEW.state,
 CASE NEW.state WHEN 'failed' THEN '执行失败，请打开原会话核对' WHEN 'stopped' THEN '已停止' ELSE '执行中断' END,NEW.updated
 FROM reviews WHERE task=NEW.id;
END;
CREATE INDEX IF NOT EXISTS step_queue ON steps(state,batch,seq);
CREATE INDEX IF NOT EXISTS reviews_batch ON reviews(conversation);
CREATE INDEX IF NOT EXISTS task_state ON tasks(state,updated);
CREATE TABLE IF NOT EXISTS private_batches (
 batch INTEGER PRIMARY KEY REFERENCES review_batches ON DELETE CASCADE
);
INSERT OR IGNORE INTO private_batches SELECT b.conversation FROM review_batches b JOIN conversations c ON c.id=b.conversation
 WHERE c.reply='已在桌面确认私聊请求，按只读权限执行并验收。' AND NOT EXISTS(SELECT 1 FROM steps WHERE batch=b.conversation);
CREATE TABLE IF NOT EXISTS token_limits (
 batch INTEGER PRIMARY KEY REFERENCES policies ON DELETE CASCADE, cap INTEGER NOT NULL CHECK(cap BETWEEN 1 AND 100000000)
);
CREATE INDEX IF NOT EXISTS facts_by_context ON knowledge(context,state,name);
CREATE INDEX IF NOT EXISTS attempts_by_batch ON attempts(conversation,at);
PRAGMA user_version=8;
UPDATE tasks SET state='interrupted' WHERE state='checking';
COMMIT;
