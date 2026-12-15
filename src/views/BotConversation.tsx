import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { BotAvatar } from "../components/BotAvatar";
import { Icon } from "../components/Icon";
import { AGENT_KINDS, AGENT_LABEL, AGENT_MODEL_KEY } from "../lib/agents";
import { api } from "../lib/api";
import { bot, type Board, type Task } from "../lib/bot";
import { localStorageGet, localStorageSet, run, useStore } from "../lib/store";
import type { AgentKind, Scope, SessionMeta } from "../lib/types";
import { useModelList } from "../lib/useModelList";
import { errMsg } from "../lib/util";

export const states: Record<string, string> = {
  waiting: "等你回答",
  interrupted: "已中断",
  review: "待核对",
  failed: "执行失败",
  stopped: "已停止",
  done: "本轮结束",
  running: "执行中",
  starting: "启动中",
};

type Props = {
  data: Board;
  label: (scope: Scope) => string;
  jump: (session: SessionMeta) => void;
  details: (task: Task) => ReactNode;
  refresh: () => Promise<void>;
};

function Progress({ task, label, jump, details }: Pick<Props, "label" | "jump" | "details"> & { task: Task }) {
  const session = useStore((s) => s.sessions.find((m) => m.id === task.sid));
  const [expanded, setExpanded] = useState(false);
  const [answer, setAnswer] = useState("");
  useEffect(() => {
    setAnswer("");
    if (task.state !== "done") return;
    let live = true;
    api
      .sessionDetail(task.sid)
      .then(({ items }) => {
        const text = items.reverse().find((i) => i.kind === "assistant" && i.text)?.text;
        if (live && text) setAnswer(text.length > 480 ? text.slice(0, 480) + "…" : text);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [task.sid, task.state, task.updated]);
  return (
    <div className="bot-progress">
      <div className="bot-row">
        <strong>
          T{task.id} · {session ? label(session.scope) : "正在同步会话…"}
        </strong>
        <span className={"bot-state " + task.state}>{states[task.state]}</span>
      </div>
      <p>{task.goal}</p>
      {answer && <p className="bot-result">{answer}</p>}
      <div className="bot-actions">
        {session && (
          <small>
            {AGENT_LABEL[session.agent]} ·{" "}
            {session.access === "readonly" ? "只读" : session.access === "full" ? "完全访问" : "可编辑"}
            {!!session.files.length && " · " + session.files.length + " 个文件"}
          </small>
        )}
        <div className="grow" />
        {session?.status === "running" && (
          <button className="btn sm" onClick={() => run(() => api.sessionStop(task.sid))}>
            停止本轮
          </button>
        )}
        <button className="btn sm ghost" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
          {expanded ? "收起" : "更多操作"}
        </button>
        {session && (
          <button className="btn sm" onClick={() => jump(session)}>
            {task.state === "waiting" ? "去回答" : "打开会话"}
          </button>
        )}
      </div>
      {expanded && details(task)}
    </div>
  );
}

// Tasks handed over by the user and IM approvals appear as conversation events.
function timeline(data: Board) {
  const tasks = new Map(data.tasks.map((t) => [t.id, t]));
  const linked = new Set<number>();
  const turns = new Map(data.chat.map((c) => [c.id, { ...c, jobs: [] as Task[] }]));
  for (const link of data.links) {
    const task = tasks.get(link.task);
    const turn = turns.get(link.conversation);
    if (task && turn) {
      turn.jobs.push(task);
      linked.add(task.id);
    }
  }
  const events = data.tasks
    .filter((t) => !linked.has(t.id))
    .map((t) => ({
      id: -t.id,
      message: "",
      reply: "已接入会话，正在跟进。",
      at: t.updated,
      jobs: [t],
    }));
  return [...turns.values(), ...events].sort((a, b) => a.at - b.at);
}

export function BotConversation({ data, refresh, ...props }: Props) {
  const settings = useStore((s) => s.settings);
  const count = useStore((s) => s.workspaces.length);
  const [agent, setAgent] = useState<AgentKind>(
    () => AGENT_KINDS.find((a) => a === localStorageGet("bot.agent")) ?? settings?.defaultAgent ?? "codex",
  );
  const [model, setModel] = useState(() => localStorageGet("bot.model." + agent) ?? "");
  const { list } = useModelList(agent);
  const [edit, setEdit] = useState(false);
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState("");
  const input = useRef<HTMLTextAreaElement>(null);
  const log = useRef<HTMLElement>(null);
  const turns = timeline(data);
  const last = data.chat[data.chat.length - 1];
  const pending = last?.reply === null;
  const busy = !!sending || pending;
  const [limit, setLimit] = useState(20);
  useLayoutEffect(() => {
    if (log.current) log.current.scrollTop = log.current.scrollHeight;
  }, [last?.id, last?.reply, sending, data.links.length]);

  async function submit() {
    const message = draft.trim();
    if (!message || busy) return;
    setSending(message);
    setDraft("");
    try {
      await bot({ op: "chat", message, agent, model: model.trim(), edit });
    } catch (e) {
      setDraft(message);
      useStore.getState().toast(errMsg(e), "error");
    } finally {
      await refresh();
      setSending("");
      input.current?.focus();
    }
  }

  return (
    <>
      <article className="bot-log" ref={log} role="log" aria-label="全局对话消息">
        {!turns.length && !sending && (
          <div className="bot-greeting">
            <BotAvatar size={52} />
            <h3>今天要推进什么工作？</h3>
            <p>
              {count
                ? "我会在已有工作区启动 AI 会话，跨区需求会拆分执行。你可以随时回来查看进展。"
                : "还没有工作区。请先在侧栏手动创建工作区，我就可以帮你分派工作。"}
            </p>
            {!!count && (
              <button
                className="btn ghost"
                onClick={() => {
                  setDraft("哪些会话需要我处理？");
                  input.current?.focus();
                }}
              >
                哪些会话需要我处理？
              </button>
            )}
          </div>
        )}
        {turns.length > limit && (
          <button className="btn ghost sm" onClick={() => setLimit(limit + 20)}>
            查看更早的消息
          </button>
        )}
        {turns.slice(-limit).map((turn) => (
          <div key={turn.id} className="bot-turn">
            {turn.message && <div className="bot-bubble">{turn.message}</div>}
            <div className="bot-reply">
              <BotAvatar />
              <div className="grow">
                <small>
                  主 Bot ·{" "}
                  {new Date(turn.at).toLocaleString([], { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" })}
                </small>
                <p>{turn.reply ?? "正在分析需求和工作区…"}</p>
                {turn.jobs.length > 1 && (
                  <small>
                    共 {turn.jobs.length} 个会话 · {turn.jobs.filter((t) => t.state === "done").length} 个已结束
                  </small>
                )}
                {turn.jobs.map((task) => (
                  <Progress key={task.id} task={task} {...props} />
                ))}
              </div>
            </div>
          </div>
        ))}
        {sending && !pending && last?.message !== sending && (
          <div className="bot-turn">
            <div className="bot-bubble">{sending}</div>
            <p>正在分析需求和工作区…</p>
          </div>
        )}
      </article>
      <form
        className="bot-start"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <textarea
          ref={input}
          autoFocus
          rows={2}
          aria-label="给主 Bot 发消息"
          maxLength={6000}
          placeholder="描述需求，或询问进度…  Shift + Enter 换行"
          value={draft}
          readOnly={busy}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && e.keyCode !== 229) {
              e.preventDefault();
              void submit();
            }
          }}
        />
        <div className="bot-actions">
          <select
            aria-label="Bot Agent"
            value={agent}
            disabled={busy}
            onChange={(e) => {
              const next = e.target.value as AgentKind;
              localStorageSet("bot.agent", next);
              setAgent(next);
              setModel(localStorageGet("bot.model." + next) ?? "");
            }}
          >
            {AGENT_KINDS.map((a) => (
              <option key={a} value={a}>
                {AGENT_LABEL[a]}
              </option>
            ))}
          </select>
          <input
            aria-label="Bot 模型"
            list="bot-models"
            value={model}
            disabled={busy}
            maxLength={128}
            placeholder={settings?.[AGENT_MODEL_KEY[agent]] || "默认模型"}
            title="选择或输入模型 ID，留空跟随 Agent 默认模型"
            onChange={(e) => {
              setModel(e.target.value);
              localStorageSet("bot.model." + agent, e.target.value);
            }}
          />
          <datalist id="bot-models">
            {list?.models.map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </datalist>
          <select
            aria-label="执行权限"
            value={edit ? "edit" : "readonly"}
            disabled={busy}
            onChange={(e) => setEdit(e.target.value === "edit")}
          >
            <option value="readonly">只读</option>
            <option value="edit">允许编辑</option>
          </select>
          <button className="btn primary" disabled={busy || !draft.trim()}>
            <Icon name="send" size={14} />
            {busy ? "处理中" : "发送"}
          </button>
        </div>
      </form>
    </>
  );
}
