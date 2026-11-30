import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { run, scopeKey, useStore } from "../lib/store";
import type { AgentKind, Scope } from "../lib/types";
import { timeAgo } from "../lib/util";
import { openMenu } from "../components/ContextMenu";
import { confirmOk, promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { ChangesPanel } from "./ChangesPanel";
import { ChatView } from "./ChatView";

export function SessionsView({ scope }: { scope: Scope }) {
  const all = useStore((s) => s.sessions);
  const settings = useStore((s) => s.settings);
  const active = useStore((s) => s.activeSession[scopeKey(scope)]);
  const setActive = useStore((s) => s.setActiveSession);
  const [showPanel, setShowPanel] = useState(true);

  const sessions = all
    .filter((s) => s.scope.kind === scope.kind && s.scope.id === scope.id)
    .sort((a, b) => b.updatedAt - a.updatedAt);
  const current = sessions.find((s) => s.id === active) ?? sessions[0];

  useEffect(() => {
    if (current && current.id !== active) setActive(scope, current.id);
  }, [current, active, scope, setActive]);

  const create = async (agent: AgentKind) => {
    const m = await run(() => api.sessionCreate({ scope, agent, access: settings?.defaultAccess }));
    if (m) {
      useStore.getState().upsertSession(m);
      setActive(scope, m.id);
    }
  };

  const remove = async (id: string) => {
    if (!(await confirmOk({ title: "删除会话", message: "将删除该会话的记录（不会撤销已修改的文件）。", danger: true, okText: "删除" }))) return;
    if ((await run(() => api.sessionDelete(id))) !== undefined) useStore.getState().removeSession(id);
  };

  const rename = async (id: string, title: string) => {
    const t = await promptDialog({ title: "重命名会话", initial: title });
    if (!t) return;
    const m = await run(() => api.sessionPatch(id, { title: t }));
    if (m) useStore.getState().upsertSession(m);
  };

  return (
    <div className={`sessions ${showPanel ? "" : "no-panel"}`}>
      <div className="session-list">
        <div className="session-new">
          <button className="btn primary grow" onClick={() => create(settings?.defaultAgent ?? "claude")}>
            <Icon name="plus" size={14} /> 新会话
          </button>
          <button
            className="btn"
            title="选择 Agent"
            onClick={(e) =>
              openMenu(e, [
                { label: "新建 Claude Code 会话", onClick: () => create("claude") },
                { label: "新建 Codex 会话", onClick: () => create("codex") },
              ])
            }
          >
            ▾
          </button>
        </div>
        <div className="session-items">
          {sessions.map((s) => (
            <div
              key={s.id}
              className={`session-item ${current?.id === s.id ? "active" : ""}`}
              onClick={() => setActive(scope, s.id)}
              onContextMenu={(e) =>
                openMenu(e, [
                  { label: "重命名", onClick: () => rename(s.id, s.title) },
                  { label: "停止", disabled: s.status !== "running", onClick: () => run(() => api.sessionStop(s.id)) },
                  { separator: true },
                  { label: "删除会话", danger: true, onClick: () => remove(s.id) },
                ])
              }
            >
              <div className="row">
                <span className={`dot ${s.status}`} />
                <span className="ellipsis grow">{s.title}</span>
              </div>
              <div className="session-sub">
                <span className={`agent-tag ${s.agent}`}>{s.agent === "claude" ? "Claude" : "Codex"}</span>
                {s.files.length > 0 && <span>{s.files.length} 个文件</span>}
                <span className="grow" />
                <span>{timeAgo(s.updatedAt)}</span>
              </div>
            </div>
          ))}
          {sessions.length === 0 && <div className="side-empty">还没有会话</div>}
        </div>
      </div>

      <div className="session-main">
        {current ? (
          <ChatView key={current.id} session={current} />
        ) : (
          <div className="placeholder">
            <Icon name="chat" size={36} />
            <div>在此仓库/工作区下与本地 AI 工具协作</div>
            <div className="row gap">
              <button className="btn primary" onClick={() => create("claude")}>新建 Claude Code 会话</button>
              <button className="btn" onClick={() => create("codex")}>新建 Codex 会话</button>
            </div>
          </div>
        )}
        <button className="panel-toggle" title={showPanel ? "隐藏改动面板" : "显示改动面板"} onClick={() => setShowPanel(!showPanel)}>
          <Icon name="chevron" size={14} className={showPanel ? "" : "flip"} />
        </button>
      </div>

      {showPanel && <ChangesPanel scope={scope} session={current} />}
    </div>
  );
}
