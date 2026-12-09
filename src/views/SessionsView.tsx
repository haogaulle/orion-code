import { useEffect, useState, type MouseEvent } from "react";
import { api } from "../lib/api";
import { run, scopeKey, useStore } from "../lib/store";
import { AGENT_KINDS, AGENT_LABEL, AGENT_SHORT, defaultAgentOf } from "../lib/agents";
import type { AgentKind, Scope } from "../lib/types";
import { errMsg, timeAgo } from "../lib/util";
import { openMenu } from "../components/ContextMenu";
import { confirmOk, promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { ChangesPanel } from "./ChangesPanel";
import { FilePreview } from "./FilePreview";
import { usePreview } from "../lib/preview";
import { isSideToggleKey, SIDE_TOGGLE_HINT } from "../lib/keys";
import { ChatView } from "./ChatView";

export function SessionsView({ scope }: { scope: Scope }) {
  const all = useStore((s) => s.sessions);
  const settings = useStore((s) => s.settings);
  const active = useStore((s) => s.activeSession[scopeKey(scope)]);
  const setActive = useStore((s) => s.setActiveSession);
  // In the "chat" layout the right side panel already holds changes, so the session panel starts hidden.
  const [showPanel, setShowPanel] = useState(() => useStore.getState().settings?.layout === "tabs");
  const preview = usePreview((s) => s.byScope[scopeKey(scope)]);
  // Opening a file shows the side panel even if it was hidden.
  useEffect(() => {
    if (preview) setShowPanel(true);
  }, [preview?.n]); // eslint-disable-line react-hooks/exhaustive-deps
  // In the "tabs" layout this panel is the right side panel, so Ctrl+Alt+B toggles it
  // (in the "chat" layout the shortcut belongs to the layout's own side panel).
  const tabsLayout = settings?.layout === "tabs";
  useEffect(() => {
    if (!tabsLayout) return;
    const onKey = (e: KeyboardEvent) => {
      if (!isSideToggleKey(e)) return;
      e.preventDefault();
      e.stopPropagation();
      setShowPanel((v) => !v);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [tabsLayout]);
  /** Multi-select: in select mode a plain click toggles; Ctrl/⌘-click and Shift-click work anytime. */
  const [selectMode, setSelectMode] = useState(false);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [anchor, setAnchor] = useState<string | null>(null);

  const sessions = all
    .filter((s) => s.scope.kind === scope.kind && s.scope.id === scope.id)
    .sort((a, b) => b.updatedAt - a.updatedAt);
  const current = sessions.find((s) => s.id === active) ?? sessions[0];

  useEffect(() => {
    if (current && current.id !== active) setActive(scope, current.id);
  }, [current, active, scope, setActive]);

  // The open session counts as read once the window is in front of the user.
  const currentUnread = !!current?.unread && current.status !== "running";
  const currentId = current?.id;
  useEffect(() => {
    if (!currentUnread || !currentId) return;
    const check = () => {
      if (document.visibilityState === "visible" && document.hasFocus()) useStore.getState().markRead(currentId);
    };
    check();
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
    };
  }, [currentUnread, currentId]);

  // Drop ids that no longer exist in this scope (deleted elsewhere, scope switched).
  const ids = sessions.map((s) => s.id);
  const idsKey = ids.join("|");
  useEffect(() => {
    setPicked((p) => {
      const next = new Set([...p].filter((id) => ids.includes(id)));
      return next.size === p.size ? p : next;
    });
  }, [idsKey]);
  useEffect(() => {
    setSelectMode(false);
    setPicked(new Set());
    setAnchor(null);
  }, [scope.kind, scope.id]);

  const selecting = selectMode || picked.size > 0;
  const exitSelect = () => {
    setSelectMode(false);
    setPicked(new Set());
    setAnchor(null);
  };

  useEffect(() => {
    if (!selecting) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && exitSelect();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selecting]);

  const toggle = (id: string) => {
    setPicked((p) => {
      const next = new Set(p);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
    setAnchor(id);
  };

  const selectRange = (id: string, additive: boolean) => {
    const from = anchor ? ids.indexOf(anchor) : -1;
    const to = ids.indexOf(id);
    if (from < 0 || to < 0) return toggle(id);
    const [a, b] = from < to ? [from, to] : [to, from];
    setPicked((p) => new Set([...(additive ? p : []), ...ids.slice(a, b + 1)]));
  };

  const onItemClick = (e: MouseEvent, id: string) => {
    const mod = e.ctrlKey || e.metaKey;
    if (e.shiftKey) {
      e.preventDefault();
      // Shift-click outside select mode starts the range at the open session.
      if (!anchor && current) setAnchor(current.id);
      return selectRange(id, mod);
    }
    if (mod) {
      // First Ctrl-click also picks the open session, like a file manager.
      if (picked.size === 0 && !selectMode && current && current.id !== id) {
        setPicked(new Set([current.id, id]));
        setAnchor(id);
        return;
      }
      return toggle(id);
    }
    if (selectMode) return toggle(id);
    if (picked.size > 0) exitSelect();
    setActive(scope, id);
  };

  const removeMany = async (list: string[]) => {
    if (list.length === 0) return;
    if (list.length === 1) return remove(list[0]);
    const running = sessions.filter((s) => list.includes(s.id) && s.status === "running").length;
    const ok = await confirmOk({
      title: "删除会话",
      message:
        `将删除选中的 ${list.length} 个会话的记录（不会撤销已修改的文件）。` +
        (running > 0 ? `其中 ${running} 个正在运行，会先被停止。` : ""),
      danger: true,
      okText: `删除 ${list.length} 个`,
    });
    if (!ok) return;
    let failed = 0;
    let lastErr: unknown;
    for (const id of list) {
      try {
        await api.sessionDelete(id);
        useStore.getState().removeSession(id);
      } catch (e) {
        failed++;
        lastErr = e;
      }
    }
    const done = list.length - failed;
    if (failed > 0) useStore.getState().toast(`${failed} 个会话删除失败：${errMsg(lastErr)}`, "error");
    else useStore.getState().toast(`已删除 ${done} 个会话`, "success");
    exitSelect();
  };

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
    <div className={`sessions ${showPanel ? (preview ? "previewing" : "") : "no-panel"}`}>
      <div className="session-list">
        <div className="session-new">
          <button className="btn primary grow" onClick={() => create(defaultAgentOf(settings))}>
            <Icon name="plus" size={14} /> 新会话
          </button>
          <button
            className="btn"
            title="选择 Agent"
            onClick={(e) =>
              openMenu(
                e,
                AGENT_KINDS.map((a) => ({ label: `新建 ${AGENT_LABEL[a]} 会话`, onClick: () => create(a) })),
              )
            }
          >
            ▾
          </button>
        </div>
        {selecting && (
          <div className="session-select-bar">
            <span className="grow">已选 {picked.size} 个</span>
            <button
              className="btn xs ghost"
              onClick={() => setPicked(picked.size === ids.length ? new Set() : new Set(ids))}
            >
              {picked.size === ids.length && ids.length > 0 ? "全不选" : "全选"}
            </button>
            <button className="btn xs danger" disabled={picked.size === 0} onClick={() => removeMany([...picked])}>
              <Icon name="trash" size={12} /> 删除
            </button>
            <button className="btn xs ghost" onClick={exitSelect}>取消</button>
          </div>
        )}
        <div className="session-items">
          {sessions.map((s) => (
            <div
              key={s.id}
              className={`session-item ${current?.id === s.id && !selecting ? "active" : ""} ${picked.has(s.id) ? "picked" : ""} ${s.unread && s.status !== "running" ? "unread" : ""}`}
              onClick={(e) => onItemClick(e, s.id)}
              onContextMenu={(e) => {
                // Right-clicking a picked row acts on the whole selection.
                if (picked.size > 1 && picked.has(s.id)) {
                  const list = [...picked];
                  return openMenu(e, [
                    { label: `删除所选 ${list.length} 个会话`, danger: true, onClick: () => removeMany(list) },
                    { label: "取消选择", onClick: exitSelect },
                  ]);
                }
                openMenu(e, [
                  { label: "重命名", onClick: () => rename(s.id, s.title) },
                  { label: "停止", disabled: s.status !== "running", onClick: () => run(() => api.sessionStop(s.id)) },
                  ...(s.unread && s.status !== "running" ? [{ label: "标为已读", onClick: () => useStore.getState().markRead(s.id) }] : []),
                  {
                    label: "多选",
                    onClick: () => {
                      setSelectMode(true);
                      setPicked(new Set([s.id]));
                      setAnchor(s.id);
                    },
                  },
                  { separator: true },
                  { label: "删除会话", danger: true, onClick: () => remove(s.id) },
                ]);
              }}
            >
              <div className="row">
                {selecting && (
                  <input
                    type="checkbox"
                    className="session-check"
                    checked={picked.has(s.id)}
                    onClick={(e) => e.stopPropagation()}
                    onChange={() => toggle(s.id)}
                  />
                )}
                <span
                  className={`dot ${s.status} ${s.unread && s.status !== "running" ? "unread" : ""} ${s.waiting && s.status === "running" ? "waiting" : ""}`}
                  title={s.waiting && s.status === "running" ? "等待你的回答" : s.unread && s.status !== "running" ? (s.status === "error" ? "已结束（出错），未查看" : "已完成，未查看") : undefined}
                />
                <span className="ellipsis grow">{s.title}</span>
              </div>
              <div className="session-sub">
                <span className={`agent-tag ${s.agent}`}>{AGENT_SHORT[s.agent] ?? s.agent}</span>
                {(s.extraScopes?.length ?? 0) > 0 && (
                  <span className="session-extra" title={`已附加 ${s.extraScopes!.length} 个工作目录`}>
                    +{s.extraScopes!.length} 目录
                  </span>
                )}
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
              {AGENT_KINDS.map((a, idx) => (
                <button key={a} className={idx === 0 ? "btn primary" : "btn"} onClick={() => create(a)}>
                  新建 {AGENT_LABEL[a]} 会话
                </button>
              ))}
            </div>
          </div>
        )}
        <button className="panel-toggle" title={`${showPanel ? "隐藏侧边栏" : "显示侧边栏"}${tabsLayout ? ` (${SIDE_TOGGLE_HINT})` : ""}`} onClick={() => setShowPanel(!showPanel)}>
          <Icon name="chevron" size={14} className={showPanel ? "" : "flip"} />
        </button>
      </div>

      {showPanel && (preview ? <FilePreview key={preview.path} scope={scope} target={preview} /> : <ChangesPanel scope={scope} session={current} />)}
    </div>
  );
}
