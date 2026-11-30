import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { Access, AgentKind, ModelList, SessionMeta } from "../lib/types";
import { ChatItemView } from "../components/ChatItemView";
import { promptDialog } from "../components/Dialogs";
import { Loading } from "../components/Loading";
import { Icon } from "../components/Icon";
import { Picker, type PickerOption } from "../components/Picker";
import { Elapsed, liveStatus, Odometer, OrionStars, turnStart, turnSteps, turnSummaries, useJustFinished, useMotion } from "../components/ChatMotion";

const EMPTY: never[] = [];

export const ACCESS_LABEL: Record<Access, string> = { readonly: "只读/规划", edit: "可编辑", full: "完全访问" };

const ACCESS_DESC: Record<Access, string> = {
  readonly: "只读取和规划，不修改文件",
  edit: "自动接受文件修改",
  full: "跳过所有确认，可执行任意命令",
};

/** Shown until (or if) the live model list can't be read. */
const FALLBACK_MODELS: Record<AgentKind, PickerOption[]> = {
  claude: [
    { value: "opus", label: "Opus", desc: "最强，适合复杂任务" },
    { value: "sonnet", label: "Sonnet", desc: "均衡，日常编码" },
    { value: "haiku", label: "Haiku", desc: "最快，简单任务" },
  ],
  codex: [],
};

/** The models the agent's configured provider offers, asked once per app run (or on refresh). */
const modelListCache: Partial<Record<AgentKind, Promise<ModelList>>> = {};
function useModelList(agent: AgentKind) {
  const [list, setList] = useState<ModelList | null>(null);
  const [loading, setLoading] = useState(false);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    let live = true;
    const p = (modelListCache[agent] ??= api.agentModels(agent, tick > 0).catch((e) => ({ models: [], source: "", error: String(e) })));
    setLoading(true);
    p.then((l) => {
      if (live) {
        setList(l);
        setLoading(false);
      }
    });
    return () => {
      live = false;
    };
  }, [agent, tick]);
  const refresh = () => {
    delete modelListCache[agent];
    setTick((t) => t + 1);
  };
  return { list, loading, refresh };
}

/** Value used in the picker for "no --model flag, use the CLI's own default". */
const DEFAULT_VALUE = "";

const defaultModelCache: Partial<Record<AgentKind, Promise<string | null>>> = {};
function useCliDefaultModel(agent: AgentKind) {
  const [model, setModel] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    const p = (defaultModelCache[agent] ??= api.agentDefaultModel(agent).catch(() => null));
    p.then((m) => live && setModel(m));
    return () => {
      live = false;
    };
  }, [agent]);
  return model;
}

export function ChatView({ session }: { session: SessionMeta }) {
  const items = useStore((s) => s.transcripts[session.id]) ?? EMPTY;
  const loadTranscript = useStore((s) => s.loadTranscript);
  const loaded = useStore((s) => !!s.transcripts[session.id]);
  const [text, setText] = useState("");
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const running = session.status === "running";
  const motion = useMotion();
  const justFinished = useJustFinished(running, session.id);

  // Items already in the transcript when it was opened don't replay their entrance effects.
  const base = useRef({ sid: "", n: 0, loaded: false });
  if (base.current.sid !== session.id || (!base.current.loaded && loaded)) base.current = { sid: session.id, n: items.length, loaded };
  const freshFrom = base.current.n;

  const summaries = useMemo(() => (motion.finale ? turnSummaries(items) : {}), [items, motion.finale]);
  const steps = useMemo(() => turnSteps(items), [items]);
  // The reply is still streaming while it is the newest item of a running turn.
  const streamingAt = running && items[items.length - 1]?.kind === "assistant" ? items.length - 1 : -1;
  const since = running ? turnStart(items) : null;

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

  // What the CLI runs when no model is chosen: its config file, else what a
  // recent default-model session of the same agent reported.
  const configDefault = useCliDefaultModel(session.agent);
  const observedDefault = useStore((s) => {
    let best: SessionMeta | undefined;
    for (const x of s.sessions) {
      if (x.agent === session.agent && !x.model && x.activeModel && (!best || x.updatedAt > best.updatedAt)) best = x;
    }
    return best?.activeModel ?? null;
  });
  const cliDefault = configDefault ?? observedDefault;
  const { list: modelList, loading: modelsLoading, refresh: refreshModels } = useModelList(session.agent);
  const live: PickerOption[] = (modelList?.models ?? []).map((m) => ({ value: m.id, label: m.label, desc: m.desc && m.desc !== m.id ? m.desc : m.label !== m.id ? m.id : undefined }));
  const presets = live.length ? live : FALLBACK_MODELS[session.agent];
  const selected = session.model ?? DEFAULT_VALUE;
  const modelOptions: PickerOption[] = [
    { value: DEFAULT_VALUE, label: "默认", desc: cliDefault ? `跟随 CLI 配置 · ${cliDefault}` : "跟随 CLI 配置" },
    ...presets,
  ];
  if (selected && !presets.some((o) => o.value === selected)) modelOptions.push({ value: selected, label: selected, desc: "自定义" });
  const presetLabel = presets.find((o) => o.value === selected)?.label ?? selected;
  const modelLabel = session.activeModel || (selected ? presetLabel : cliDefault) || "默认";
  const modelNote = modelsLoading ? (
    "正在获取模型列表…"
  ) : modelList?.error ? (
    <span className="warn" title={modelList.error}>
      {live.length ? `部分来源不可用 · ${modelList.source}` : "未能获取模型列表"}：{modelList.error.length > 120 ? modelList.error.slice(0, 120) + "…" : modelList.error}
    </span>
  ) : modelList?.source ? (
    `来源：${modelList.source}`
  ) : null;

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
        {motion.orion && items.length > 0 && (
          <OrionStars steps={steps.steps} complete={!running && steps.finished === "ok"} celebrate={justFinished} />
        )}
      </div>

      <div
        className="chat-scroll"
        ref={scroller}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
        }}
      >
        {!loaded && <Loading text="加载会话记录" />}
        {items.length === 0 && loaded && (
          <div className="chat-empty">
            <div className="chat-empty-title">在 <b>{session.cwd}</b> 中与 {session.agent === "claude" ? "Claude Code" : "Codex"} 协作</div>
            <div className="muted">会话会通过本地 CLI 运行，修改的文件会显示在右侧。</div>
          </div>
        )}
        {items.map((it, i) => (
          <ChatItemView
            key={it.id}
            item={it}
            fresh={i >= freshFrom}
            streaming={i === streamingAt}
            motion={motion}
            summary={summaries[it.id]}
          />
        ))}
        {running &&
          (motion.shimmer ? (
            <LiveStatus text={liveStatus(items)} since={since} />
          ) : (
            <div className="thinking"><span className="spinner" /> 正在工作…</div>
          ))}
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
          <Picker
            icon="spark"
            label={modelLabel}
            title={session.activeModel ? `当前模型：${session.activeModel}` : "选择模型"}
            heading="模型"
            options={modelOptions}
            value={selected}
            disabled={running}
            note={modelNote}
            searchable={10}
            onSelect={(v) => patch({ model: v })}
            footer={[
              { label: modelsLoading ? "正在刷新…" : "刷新模型列表", onClick: refreshModels },
              {
                label: "自定义模型…",
                onClick: async () => {
                  const m = await promptDialog({ title: "自定义模型", label: "输入 CLI 支持的模型名称或别名", initial: session.model ?? "" });
                  if (m && m.trim()) patch({ model: m.trim() });
                },
              },
            ]}
          />
          <Picker
            label={ACCESS_LABEL[session.access]}
            title="操作权限"
            heading="操作权限"
            options={(Object.keys(ACCESS_LABEL) as Access[]).map((a) => ({ value: a, label: ACCESS_LABEL[a], desc: ACCESS_DESC[a] }))}
            value={session.access}
            disabled={running}
            onSelect={(v) => patch({ access: v as Access })}
          />
          <span className="muted small stats">
            {session.turns} 轮 · <Odometer value={session.inputTokens + session.outputTokens} animate={motion.finale} /> tokens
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

/** "正在阅读 Login.tsx · 3.2s", with a sheen across the text; re-keyed so each new status slides in. */
function LiveStatus({ text, since }: { text: string; since: number | null }) {
  return (
    <div className="thinking live">
      <span className="spinner" />
      <span className="live-label" key={text}>{text}…</span>
      {since !== null && <Elapsed since={since} />}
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
