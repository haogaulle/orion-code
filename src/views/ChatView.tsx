import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { Access, SessionMeta } from "../lib/types";
import { ChatItemView } from "../components/ChatItemView";
import { promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";

const EMPTY: never[] = [];

export const ACCESS_LABEL: Record<Access, string> = { readonly: "只读/规划", edit: "可编辑", full: "完全访问" };

export function ChatView({ session }: { session: SessionMeta }) {
  const items = useStore((s) => s.transcripts[session.id]) ?? EMPTY;
  const loadTranscript = useStore((s) => s.loadTranscript);
  const loaded = useStore((s) => !!s.transcripts[session.id]);
  const [text, setText] = useState("");
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const running = session.status === "running";

  useEffect(() => {
    if (!loaded) loadTranscript(session.id);
  }, [session.id, loaded, loadTranscript]);

  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [items]);

  useEffect(() => {
    stick.current = true;
    const draft = sessionStorageGet(`draft.${session.id}`);
    setText(draft ?? "");
  }, [session.id]);

  const send = async () => {
    const t = text.trim();
    if (!t || running) return;
    setText("");
    sessionStorageSet(`draft.${session.id}`, "");
    stick.current = true;
    const ok = await run(() => api.sessionSend(session.id, t));
    if (ok === undefined) setText(t);
  };

  const patch = async (p: { title?: string; model?: string; access?: Access }) => {
    const m = await run(() => api.sessionPatch(session.id, p));
    if (m) useStore.getState().upsertSession(m);
  };

  return (
    <div className="chat">
      <div className="chat-head">
        <span className={`agent-badge ${session.agent}`}>{session.agent === "claude" ? "Claude" : "Codex"}</span>
        <span
          className="chat-title ellipsis"
          title="点击重命名"
          onClick={async () => {
            const t = await promptDialog({ title: "重命名会话", initial: session.title });
            if (t) patch({ title: t });
          }}
        >
          {session.title}
        </span>
        <div className="grow" />
        <select className="input sm" value={session.access} disabled={running} title="权限" onChange={(e) => patch({ access: e.target.value as Access })}>
          {(Object.keys(ACCESS_LABEL) as Access[]).map((a) => <option key={a} value={a}>{ACCESS_LABEL[a]}</option>)}
        </select>
        <button
          className="btn sm"
          disabled={running}
          title="模型（留空使用 CLI 默认）"
          onClick={async () => {
            const m = await promptDialog({ title: "设置模型", label: "模型名称，留空则使用 CLI 默认模型（例如 opus / sonnet / gpt-5-codex）", initial: session.model ?? " " });
            if (m !== null) patch({ model: m.trim() });
          }}
        >
          {session.model || "默认模型"}
        </button>
      </div>

      <div
        className="chat-scroll"
        ref={scroller}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
        }}
      >
        {items.length === 0 && loaded && (
          <div className="chat-empty">
            <div className="chat-empty-title">在 <b>{session.cwd}</b> 中与 {session.agent === "claude" ? "Claude Code" : "Codex"} 协作</div>
            <div className="muted">会话会通过本地 CLI 运行，修改的文件会显示在右侧。</div>
          </div>
        )}
        {items.map((it) => <ChatItemView key={it.id} item={it} />)}
        {running && <div className="thinking"><span className="spinner" /> 正在工作…</div>}
      </div>

      <div className="composer">
        <textarea
          value={text}
          placeholder={running ? "Agent 正在工作，完成后可继续发送…" : "输入消息，Enter 发送，Shift+Enter 换行"}
          onChange={(e) => {
            setText(e.target.value);
            sessionStorageSet(`draft.${session.id}`, e.target.value);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              send();
            }
          }}
          rows={3}
        />
        <div className="composer-bar">
          <span className="muted small">
            {session.turns} 轮 · {(session.inputTokens + session.outputTokens).toLocaleString()} tokens
            {session.costUsd > 0 && ` · $${session.costUsd.toFixed(3)}`}
          </span>
          <div className="grow" />
          {running ? (
            <button className="btn danger sm" onClick={() => run(() => api.sessionStop(session.id))}><Icon name="stop" size={13} /> 停止</button>
          ) : (
            <button className="btn primary sm" disabled={!text.trim()} onClick={send}><Icon name="send" size={13} /> 发送</button>
          )}
        </div>
      </div>
    </div>
  );
}

function sessionStorageGet(k: string) {
  try {
    return sessionStorage.getItem(k);
  } catch {
    return null;
  }
}
function sessionStorageSet(k: string, v: string) {
  try {
    sessionStorage.setItem(k, v);
  } catch {
    /* ignore */
  }
}
