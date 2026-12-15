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
UPDATE installs SET code=NULL,expires=NULL;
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
CREATE TABLE IF NOT EXISTS rooms (
 channel TEXT PRIMARY KEY REFERENCES installs ON DELETE CASCADE, code TEXT, expires INTEGER,
 peer TEXT, confirmed INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS room_tasks (
 channel TEXT NOT NULL REFERENCES rooms ON DELETE CASCADE, task INTEGER NOT NULL,
 PRIMARY KEY(channel,task), FOREIGN KEY(channel,task) REFERENCES grants(channel,task) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS room_delivery (
 delivery TEXT PRIMARY KEY REFERENCES outbox ON DELETE CASCADE, channel TEXT NOT NULL, task INTEGER NOT NULL,
 FOREIGN KEY(channel,task) REFERENCES room_tasks(channel,task) ON DELETE CASCADE
);
CREATE TRIGGER IF NOT EXISTS clean_room_delivery BEFORE DELETE ON room_delivery
BEGIN
 DELETE FROM outbox WHERE id=OLD.delivery;
END;
DELETE FROM rooms WHERE confirmed=0;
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
-- Independent group bindings never create a DM grant. Deleting a binding
-- removes its children, including receipts that predate task assignment.
CREATE TABLE IF NOT EXISTS control_rooms (
 channel TEXT PRIMARY KEY REFERENCES rooms ON DELETE CASCADE,
 expected TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS control_tasks (
 channel TEXT NOT NULL REFERENCES control_rooms ON DELETE CASCADE,
 task INTEGER NOT NULL REFERENCES tasks ON DELETE CASCADE,
 starting_sid TEXT, start_expires INTEGER,
 PRIMARY KEY(channel,task)
);
CREATE TABLE IF NOT EXISTS control_requests (
 request INTEGER PRIMARY KEY REFERENCES requests ON DELETE CASCADE,
 channel TEXT NOT NULL REFERENCES control_rooms ON DELETE CASCADE, task INTEGER,
 FOREIGN KEY(channel,task) REFERENCES control_tasks ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS control_delivery (
 delivery TEXT PRIMARY KEY REFERENCES outbox ON DELETE CASCADE,
 channel TEXT NOT NULL REFERENCES control_rooms ON DELETE CASCADE, task INTEGER,
 pending INTEGER REFERENCES requests ON DELETE CASCADE, proactive INTEGER NOT NULL DEFAULT 0,
 FOREIGN KEY(channel,task) REFERENCES control_tasks ON DELETE CASCADE
);
CREATE TRIGGER IF NOT EXISTS clean_control_request BEFORE DELETE ON control_requests
BEGIN
 DELETE FROM requests WHERE id=OLD.request;
END;
CREATE TRIGGER IF NOT EXISTS clean_control_delivery BEFORE DELETE ON control_delivery
BEGIN
 DELETE FROM outbox WHERE id=OLD.delivery;
END;
-- Revocation during asynchronous session preparation must survive re-grant.
CREATE TRIGGER IF NOT EXISTS cancel_control_start BEFORE DELETE ON control_tasks
BEGIN
 UPDATE tasks SET state='interrupted' WHERE id=OLD.task AND sid=OLD.starting_sid AND state='starting';
END;
CREATE VIEW IF NOT EXISTS visible_room_tasks AS
 SELECT channel,task,0 AS control FROM room_tasks
 UNION ALL SELECT channel,task,1 FROM control_tasks;
CREATE VIEW IF NOT EXISTS authorized_requests AS
 SELECT r.*,cr.request IS NOT NULL AS control FROM requests r
 JOIN installs i ON i.id=r.channel
 LEFT JOIN control_requests cr ON cr.request=r.id
 LEFT JOIN control_rooms b ON b.channel=cr.channel
 LEFT JOIN rooms rm ON rm.channel=b.channel
 WHERE (cr.request IS NULL AND i.approved=1 AND (r.task IS NULL OR EXISTS
    (SELECT 1 FROM grants WHERE channel=r.channel AND task=r.task)))
 OR (cr.channel=r.channel AND rm.confirmed=1 AND rm.peer=b.expected AND cr.task IS r.task
    AND (r.task IS NULL OR EXISTS (SELECT 1 FROM control_tasks WHERE channel=r.channel AND task=r.task)));
PRAGMA user_version=4;
COMMIT;
