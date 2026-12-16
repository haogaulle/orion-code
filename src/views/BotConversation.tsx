import { NovaPlan, NovaPolicy, defaultPolicy } from "./NovaPlan";
import { Fragment, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ChatItemView } from "../components/ChatItemView";
import { ModelPicker } from "../components/ModelPicker";
import { Picker } from "../components/Picker";
import { Icon } from "../components/Icon";
import { AGENT_KINDS, AGENT_LABEL, AGENT_MODEL_KEY } from "../lib/agents";
import { api } from "../lib/api";
import { bot, type Board, type Task } from "../lib/bot";
import { localStorageGet, localStorageSet, run, useStore } from "../lib/store";
import type { AgentKind, Scope, SessionMeta } from "../lib/types";
import { errMsg } from "../lib/util";
import { BotTasks, taskLabel } from "./BotTasks";

type Props = {
  data: Board;
  more: () => void;
  showTasks: boolean;
  label: (scope: Scope) => string;
  jump: (session: SessionMeta) => void;
  details: (task: Task) => ReactNode;
  refresh: () => Promise<void>;
};

function Progress({ task, label, jump, details }: Pick<Props, "label" | "jump" | "details"> & { task: Task }) {
  const session = useStore((s) => s.sessions.find((m) => m.id === task.sid));
  const [expanded, setExpanded] = useState(false);
  const [answer, setAnswer] = useState("");
  const card = useRef<HTMLDivElement>(null);
  useEffect(() => {
    setAnswer("");
    if (task.state !== "done" || !card.current) return;
    // Locating an old task can mount many cards. Only read transcripts near the viewport.
    let live = true;
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (!live || !entry.isIntersecting) return;
        observer.disconnect();
        api
          .sessionDetail(task.sid)
          .then(({ items }) => {
            const text = items.reverse().find((i) => i.kind === "assistant" && i.text)?.text;
            if (live && text) setAnswer(text.length > 480 ? text.slice(0, 480) + "…" : text);
          })
          .catch(() => {});
      },
      { root: card.current.closest(".chat-scroll"), rootMargin: "200px" },
    );
    observer.observe(card.current);
    return () => {
      live = false;
      observer.disconnect();
    };
  }, [task.sid, task.state, task.updated]);
  return (
    <div ref={card} className="bot-progress" data-task={task.id} tabIndex={-1}>
      <div className="bot-row">
        <strong>
          T{task.id} · {session ? label(session.scope) : "正在同步会话…"}
        </strong>
        <span className={"bot-state " + task.state}>{taskLabel(task)}</span>
      </div>
      <p>{task.goal}</p>
      {!!task.batch && (
        <div className="bot-acceptance">
          <div className="bot-row">
            <strong>
              {task.state === "done" ? "交付报告" : task.state === "review" ? "需人工核对" : "自主验收"} · 返工{" "}
              {task.retries}/2
            </strong>
          </div>
          {task.report && <p>{task.report}</p>}
        </div>
      )}
      {!task.report && answer && <p className="bot-result">{answer}</p>}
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
    if (task && !turn && task.batch === link.conversation) linked.add(task.id);
    if (task && turn && (!data.batches?.some((b) => b.conversation === turn.id) || task.batch === turn.id)) {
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

function Delivery({
  jobs,
  conversation,
  batches,
  data,
}: {
  data: Board;
  jobs: Task[];
  conversation: number;
  batches: Board["batches"];
}) {
  const [copied, setCopied] = useState("");
  const batch = batches?.find((b) => b.conversation === conversation);
  if (!batch) return null;
  const planned = jobs.filter((t) => t.batch === conversation);
  const passed = planned.filter((t) => t.state === "done" && t.report).length;
  const queued = data.steps?.filter((s) => s.batch === conversation && !s.task && s.state === "pending").length ?? 0;
  const detached = data.attempts?.some((a) => a.conversation === conversation && !planned.some((t) => t.id === a.task));
  if (detached)
    return (
      <div className="bot-delivery">
        <strong>原任务已移交或停止跟进</strong>
        <small>原验收结论保存在下方历史中。</small>
      </div>
    );
  const pending =
    queued + planned.filter((t) => ["queued", "starting", "running", "waiting", "checking"].includes(t.state)).length;
  const remaining = batch.expected - passed - pending;
  const allPassed = passed === batch.expected;
  const complete = allPassed && (batch.expected === 1 || batch.state === "done");
  const title = complete
    ? "本次分派全部验收通过"
    : allPassed
      ? batch.state === "review"
        ? "交付需人工核对"
        : "正在核对跨工作区结果"
      : remaining
        ? "有任务需核对"
        : "正在跟进";
  return (
    <div className="bot-delivery" role="status">
      <strong>{title}</strong>
      <span>
        通过 {passed}/{batch.expected} · 进行中 {pending} · 待核对或未跟进 {remaining}
      </span>
      {allPassed && batch.summary && <p>{batch.summary}</p>}
      {complete && (
        <button
          className="btn sm ghost"
          onClick={async () => {
            const report = [
              data.chat.find((c) => c.id === conversation)?.message,
              batch.summary,
              ...planned.map((t) => "## T" + t.id + " · " + t.goal + "\n" + t.report),
            ]
              .filter(Boolean)
              .join("\n\n");
            try {
              await navigator.clipboard.writeText(report);
              setCopied("已复制");
            } catch {
              setCopied("复制失败，请手动复制");
            }
          }}
        >
          {copied || "复制交付报告"}
        </button>
      )}
      {complete && <small>下方报告仅覆盖本次分派。提交与推送需另行审批。</small>}
    </div>
  );
}

function Thinking() {
  return (
    <div className="thinking">
      <span className="spinner" /> 正在分析需求和工作区…
    </div>
  );
}

function setDraft(botDraft: string) {
  useStore.setState({ botDraft });
}

export function BotConversation({ data, refresh, more, showTasks, ...props }: Props) {
  const settings = useStore((s) => s.settings);
  const count = useStore((s) => s.workspaces.length);
  const [agent, setAgent] = useState<AgentKind>(
    () => AGENT_KINDS.find((a) => a === localStorageGet("bot.agent")) ?? settings?.defaultAgent ?? "codex",
  );
  const [model, setModel] = useState(() => localStorageGet("bot.model." + agent) ?? "");
  const [policy, setPolicy] = useState(defaultPolicy);
  const [edit, setEdit] = useState(false);
  const draft = useStore((s) => s.botDraft);
  const [sending, setSending] = useState("");
  const input = useRef<HTMLTextAreaElement>(null);
  const log = useRef<HTMLDivElement>(null);
  const atBottom = useRef(true);
  const turns = timeline(data);
  const last = data.chat[data.chat.length - 1];
  const pending = last?.reply === null;
  const busy = !!sending || pending;
  const [limit, setLimit] = useState(20);
  const [target, setTarget] = useState<{ id: number }>();
  const [pendingBatch, setPendingBatch] = useState<number>();
  useLayoutEffect(() => {
    if (!pendingBatch) return;
    const index = turns.findIndex((t) => t.id === pendingBatch);
    if (index < 0 && data.more) {
      more();
      return;
    }
    if (index >= 0 && limit < turns.length - index) {
      setLimit(turns.length - index);
      return;
    }
    log.current?.querySelector<HTMLElement>(`[data-batch="${pendingBatch}"]`)?.scrollIntoView({ block: "center" });
    setPendingBatch(undefined);
  }, [pendingBatch, data, limit]);
  function locate(id: number) {
    const task = data.tasks.find((t) => t.id === id);
    if (task?.batch && !turns.some((turn) => turn.jobs.some((t) => t.id === id))) {
      setPendingBatch(task.batch);
      return;
    }
    // A task may appear in several progress replies, including outside the current page.
    for (let i = turns.length - 1; i >= 0; i--) {
      if (turns[i].jobs.some((t) => t.id === id)) {
        setLimit(Math.max(limit, turns.length - i));
        setTarget({ id });
        return;
      }
    }
  }
  useLayoutEffect(() => {
    if (!target) return;
    const cards = log.current?.querySelectorAll<HTMLElement>(`[data-task="${target.id}"]`);
    const card = cards?.[cards.length - 1];
    card?.focus({ preventScroll: true });
    card?.scrollIntoView({ block: "center" });
  }, [target]);
  useLayoutEffect(() => {
    const el = log.current;
    if (!el) return;
    const observer = new ResizeObserver(() => {
      if (atBottom.current) el.scrollTop = el.scrollHeight;
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  useLayoutEffect(() => {
    if (log.current && (sending || atBottom.current)) log.current.scrollTop = log.current.scrollHeight;
  }, [last?.id, last?.reply, sending, data.links.length]);

  async function submit() {
    const message = draft.trim();
    if (!message || busy) return;
    if (edit && policy.preset && !policy.testWorkspace) {
      useStore.getState().toast("请在执行设置中指定可信工作区", "error");
      return;
    }
    setSending(message);
    setDraft("");
    try {
      await bot({
        op: "chat",
        message,
        agent,
        model: model.trim(),
        edit,
        policy: edit ? policy : { ...policy, preset: "", testWorkspace: "" },
      });
      setPolicy((p) => ({ ...p, preset: "", testWorkspace: "" }));
    } catch (e) {
      if (!useStore.getState().botDraft) setDraft(message);
      useStore.getState().toast(errMsg(e), "error");
    } finally {
      await refresh();
      setSending("");
      input.current?.focus();
    }
  }

  return (
    <div className="bot-split">
      <div className="chat bot-chat">
        <div
          className="chat-scroll"
          ref={log}
          role="log"
          aria-label="全局对话消息"
          onScroll={({ currentTarget: el }) => {
            atBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
          }}
        >
          {!turns.length && !sending && (
            <div className="chat-empty">
              <div className="chat-empty-title">
                与 <b>Nova</b> 协作
              </div>
              <div className="muted">
                {count
                  ? "描述需求，Nova 会分派到合适的工作区，并在右侧跟进任务。"
                  : "请先在侧栏创建工作区，Nova 才能分派任务。"}
              </div>
              {!!count && (
                <div className="bot-suggestions">
                  {["哪些会话需要我处理？", "汇总各工作区的任务进度"].map((text) => (
                    <button
                      className="btn sm"
                      key={text}
                      disabled={!!draft}
                      onClick={() => {
                        setDraft(text);
                        input.current?.focus();
                      }}
                    >
                      {text}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
          {(turns.length > limit || data.more) && (
            <button
              className="btn ghost sm"
              onClick={() => {
                if (limit >= turns.length) more();
                setLimit(limit + 40);
              }}
            >
              查看更早的消息
            </button>
          )}
          {turns.slice(-limit).map((turn) => (
            <Fragment key={turn.id}>
              {turn.message && (
                <ChatItemView item={{ id: "user-" + turn.id, kind: "user", ts: turn.at, text: turn.message }} />
              )}
              {turn.reply === null ? (
                <Thinking />
              ) : (
                <ChatItemView item={{ id: "reply-" + turn.id, kind: "assistant", ts: turn.at, text: turn.reply }} />
              )}
              <NovaPlan board={data} batch={turn.id} refresh={refresh} />
              <Delivery data={data} jobs={turn.jobs} conversation={turn.id} batches={data.batches} />
              {turn.jobs.length > 1 && !data.batches?.some((b) => b.conversation === turn.id) && (
                <small>
                  共 {turn.jobs.length} 个会话 · {turn.jobs.filter((t) => t.state === "done").length} 个已结束
                </small>
              )}
              {turn.jobs.map((task) => (
                <Progress key={task.id} task={task} {...props} />
              ))}
            </Fragment>
          ))}
          {sending && !pending && last?.message !== sending && (
            <>
              <ChatItemView item={{ id: "sending", kind: "user", ts: 0, text: sending }} />
              <Thinking />
            </>
          )}
        </div>
        <div className="composer">
          <textarea
            ref={input}
            autoFocus
            rows={3}
            aria-label="给 Nova 发消息"
            maxLength={6000}
            placeholder={busy ? "Nova 正在工作，完成后可继续发送…" : "向 Nova 描述需求，Enter 发送，Shift+Enter 换行"}
            title="Enter 发送，Shift + Enter 换行"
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
          <NovaPolicy edit={edit} value={policy} change={setPolicy} disabled={busy} />
          <div className="composer-bar">
            <Picker
              label={AGENT_LABEL[agent]}
              title="Nova Agent"
              heading="Agent"
              options={AGENT_KINDS.map((a) => ({ value: a, label: AGENT_LABEL[a] }))}
              value={agent}
              disabled={busy}
              onSelect={(value) => {
                const next = value as AgentKind;
                localStorageSet("bot.agent", next);
                setAgent(next);
                setModel(localStorageGet("bot.model." + next) ?? "");
              }}
            />
            <ModelPicker
              key={agent}
              agent={agent}
              model={model}
              cliDefault={settings?.[AGENT_MODEL_KEY[agent]]}
              disabled={busy}
              onSelect={(value) => {
                if (value.length > 128) {
                  useStore.getState().toast("模型名称不能超过 128 个字符", "error");
                  return;
                }
                setModel(value);
                localStorageSet("bot.model." + agent, value);
              }}
            />
            <Picker
              label={edit ? "可编辑" : "只读/规划"}
              title="操作权限"
              heading="操作权限"
              options={[
                { value: "readonly", label: "只读/规划", desc: "只读取和规划，不修改文件" },
                { value: "edit", label: "可编辑", desc: "允许修改工作目录中的文件" },
              ]}
              value={edit ? "edit" : "readonly"}
              disabled={busy}
              onSelect={(value) => setEdit(value === "edit")}
            />
            <div className="grow" />
            <button className="btn primary sm" disabled={busy || !draft.trim()} onClick={submit}>
              <Icon name="send" size={13} />
              {busy ? "处理中" : "发送"}
            </button>
          </div>
        </div>
      </div>
      {showTasks && (
        <BotTasks
          board={data}
          locateBatch={setPendingBatch}
          tasks={data.tasks}
          label={props.label}
          jump={props.jump}
          locate={locate}
        />
      )}
    </div>
  );
}
