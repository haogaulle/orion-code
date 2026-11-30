import { useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import { timeAgo } from "../lib/util";
import type { McpServer, SessionMeta } from "../lib/types";
import { Icon } from "./Icon";

const STATUS_LABEL: Record<string, string> = {
  connected: "已连接",
  failed: "连接失败",
  "needs-auth": "需要认证",
  pending: "连接中",
  disabled: "已禁用",
  configured: "未知",
};

const SOURCE_LABEL: Record<string, string> = {
  turn: "最近一轮对话",
  config: "Codex 配置",
  check: "手动检测",
};

/** Overall tone of the chip: worst status among enabled servers. */
function tone(servers: McpServer[]): "ok" | "warn" | "error" | "none" {
  const on = servers.filter((s) => s.status !== "disabled");
  if (!on.length) return "none";
  if (on.some((s) => s.status === "failed")) return "error";
  if (on.every((s) => s.status === "connected")) return "ok";
  return "warn";
}

/** MCP servers of a session and their connection status, in the chat header. */
export function McpStatus({ session }: { session: SessionMeta }) {
  const [open, setOpen] = useState(false);
  const [checking, setChecking] = useState(false);
  const [expanded, setExpanded] = useState<string | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const state = session.mcp;
  const servers = state?.servers ?? [];
  const enabled = servers.filter((s) => s.status !== "disabled");
  const connected = enabled.filter((s) => s.status === "connected").length;
  const t = tone(servers);
  const isCodex = session.agent === "codex";

  useEffect(() => {
    if (!open) return;
    const down = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    const key = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    window.addEventListener("mousedown", down);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("mousedown", down);
      window.removeEventListener("keydown", key);
    };
  }, [open]);

  useEffect(() => {
    setExpanded(null);
  }, [session.id]);

  const check = async () => {
    const sessionId = session.id;
    setChecking(true);
    const m = await run(() => api.sessionMcpCheck(sessionId));
    setChecking(false);
    if (m) useStore.getState().upsertSession(m);
  };

  const label = !state ? "MCP" : enabled.length ? `MCP ${connected}/${enabled.length}` : "MCP 无";
  const title = !state
    ? "MCP 连接状态：尚未获取"
    : `MCP：${enabled.length} 个服务器，${connected} 个已连接${servers.length > enabled.length ? `，${servers.length - enabled.length} 个已禁用` : ""}`;

  return (
    <div className="mcp" ref={ref}>
      <button type="button" className={`mcp-btn ${open ? "open" : ""}`} title={title} onClick={() => setOpen((o) => !o)}>
        <span className={`mcp-dot ${t}`} />
        {label}
        {checking && <span className="spinner sm" />}
      </button>
      {open && (
        <div className="mcp-menu">
          <div className="mcp-menu-head">
            <span>MCP 服务器</span>
            <div className="grow" />
            <button type="button" className="btn sm" disabled={checking} onClick={check} title={isCodex ? "读取 codex mcp list" : "运行 claude mcp list，逐个检测连接"}>
              <Icon name="refresh" size={12} /> {checking ? "检测中…" : "检测"}
            </button>
          </div>
          <div className="mcp-note">
            {state ? (
              <>
                来源：{SOURCE_LABEL[state.source] ?? state.source} · {timeAgo(state.updatedAt)}
              </>
            ) : (
              "尚未获取。发送消息后会自动更新，也可点击「检测」。"
            )}
          </div>
          {isCodex && state && (
            <div className="mcp-note">Codex 不会报告连接状态：调用过工具的服务器显示为已连接，启动失败的显示为失败，其余为未知。</div>
          )}
          <div className="mcp-list">
            {state && servers.length === 0 && <div className="mcp-note">没有配置 MCP 服务器</div>}
            {servers.map((s) => {
              const tools = s.tools ?? [];
              const isOpen = expanded === s.name;
              return (
                <div key={s.name} className={`mcp-item ${s.status}`}>
                  <div className="mcp-row" onClick={() => setExpanded(isOpen ? null : s.name)} title={s.detail}>
                    <span className={`mcp-dot ${s.status}`} />
                    <span className="mcp-name ellipsis">{s.name}</span>
                    <span className="mcp-status">{STATUS_LABEL[s.status] ?? s.status}</span>
                    {tools.length > 0 && <span className="mcp-count">{tools.length} 工具</span>}
                  </div>
                  {s.error && <div className="mcp-err">{s.error}</div>}
                  {isOpen && (
                    <div className="mcp-detail">
                      {s.detail && <div className="mcp-cmd">{s.detail}</div>}
                      {tools.length > 0 ? (
                        <div className="mcp-tools">
                          {tools.map((x) => (
                            <span key={x} className="mcp-tool">{x}</span>
                          ))}
                        </div>
                      ) : (
                        <div className="mcp-note">{isCodex ? "本会话尚未调用该服务器的工具" : "未报告工具"}</div>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
