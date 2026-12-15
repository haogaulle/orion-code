import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { bot } from "../lib/bot";
import { api } from "../lib/api";
import { run, scopeKey, useStore } from "../lib/store";
import { errMsg, uid } from "../lib/util";
import { usePreview } from "../lib/preview";
import { resolvePath, type LinkTarget } from "../lib/links";
import { FileLinkContext } from "../components/Markdown";
import { AGENT_LABEL, AGENT_SHORT } from "../lib/agents";
import type { Access, AgentKind, Attachment, ModelList, SessionMeta, Skill } from "../lib/types";
import { AttachmentChip } from "../components/Attachments";
import { SCOPE_LABEL, SkillMenu, filterSkills } from "../components/SkillMenu";
import { ChatItemView } from "../components/ChatItemView";
import { promptDialog } from "../components/Dialogs";
import { Loading } from "../components/Loading";
import { Icon } from "../components/Icon";
import { AddExtraDirsDialog, ExtraDirsBar } from "../components/ExtraDirsDialog";
import { Picker, type PickerOption } from "../components/Picker";
import { defaultEffortOf, defaultFastOf, effortName, useEffortList } from "../lib/effort";
import { Elapsed, liveStatus, Odometer, turnStart, turnSummaries, useMotion } from "../components/ChatMotion";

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
  antigravity: [],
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

/** An attachment in the composer: saved (`att`) or still being saved. */
interface PendingAtt {
  key: string;
  name: string;
  mime: string;
  size: number;
  att?: Attachment;
  preview?: string;
}

/** Composer attachments per session, kept while switching sessions. */
const draftAtts = new Map<string, PendingAtt[]>();

const skillCache = new Map<string, { at: number; list: Skill[] }>();

function readAsDataUrl(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve(String(r.result));
    r.onerror = () => reject(r.error ?? new Error("读取文件失败"));
    r.readAsDataURL(file);
  });
}

function pastedName(file: File): string {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  const stamp = `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
  const ext = (file.type.split("/")[1] ?? "bin").replace("jpeg", "jpg").replace("svg+xml", "svg");
  // Clipboard images are all called "image.png"; give them distinct names.
  if (!file.name || /^image\.\w+$/i.test(file.name)) return `paste-${stamp}.${ext}`;
  return file.name;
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

/** Show a code location from an agent reply read-only in the side panel. */
function openFileLink(session: SessionMeta, t: Extract<LinkTarget, { kind: "file" }>) {
  usePreview.getState().open(scopeKey(session.scope), { path: resolvePath(session.cwd, t.path), line: t.line, endLine: t.endLine, col: t.col });
}

export function ChatView({ session }: { session: SessionMeta }) {
  const items = useStore((s) => s.transcripts[session.id]) ?? EMPTY;
  const loadTranscript = useStore((s) => s.loadTranscript);
  const loaded = useStore((s) => !!s.transcripts[session.id]);
  const [text, setText] = useState("");
  const scroller = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const stick = useRef(true);
  const running = session.status === "running";
  const motion = useMotion();
  // Stable, so links in memoised messages don't re-render on every keystroke.
  const sessionRef = useRef(session);
  sessionRef.current = session;
  const onFileLink = useCallback((t: Extract<LinkTarget, { kind: "file" }>) => openFileLink(sessionRef.current, t), []);

  // Items already in the transcript when it was opened don't replay their entrance effects.
  const base = useRef({ sid: "", n: 0, loaded: false });
  if (base.current.sid !== session.id || (!base.current.loaded && loaded)) base.current = { sid: session.id, n: items.length, loaded };
  const freshFrom = base.current.n;

  const summaries = useMemo(() => (motion.finale ? turnSummaries(items) : {}), [items, motion.finale]);
  // The reply is still streaming while it is the newest item of a running turn.
  const streamingAt = running && items[items.length - 1]?.kind === "assistant" ? items.length - 1 : -1;
  const since = running ? turnStart(items) : null;
  // Async questions stay answerable until the user sends something else.
  const lastUser = useMemo(() => {
    for (let i = items.length - 1; i >= 0; i--) if (items[i].kind === "user") return i;
    return -1;
  }, [items]);

  // ---------- attachments ----------
  const sid = useRef(session.id);
  sid.current = session.id;
  const [atts, setAttsState] = useState<PendingAtt[]>(() => draftAtts.get(session.id) ?? []);
  const updateAtts = useCallback((sessionId: string, f: (prev: PendingAtt[]) => PendingAtt[]) => {
    const next = f(draftAtts.get(sessionId) ?? []);
    draftAtts.set(sessionId, next);
    if (sid.current === sessionId) setAttsState(next);
  }, []);
  const [dragOver, setDragOver] = useState(false);

  /** Pasted/dropped data without a path on disk: saved by the backend. */
  const addBlobs = useCallback(
    (files: File[]) => {
      const sessionId = sid.current;
      for (const file of files) {
        const key = uid();
        const name = pastedName(file);
        const mime = file.type || "application/octet-stream";
        const preview = mime.startsWith("image/") ? URL.createObjectURL(file) : undefined;
        updateAtts(sessionId, (p) => [...p, { key, name, mime, size: file.size, preview }]);
        readAsDataUrl(file)
          .then((data) => api.attachmentSave(sessionId, name, mime, data))
          .then((att) => updateAtts(sessionId, (p) => p.map((x) => (x.key === key ? { ...x, att } : x))))
          .catch((e) => {
            updateAtts(sessionId, (p) => p.filter((x) => x.key !== key));
            if (preview) URL.revokeObjectURL(preview);
            useStore.getState().toast(`无法添加附件 ${name}：${errMsg(e)}`, "error");
          });
      }
    },
    [updateAtts],
  );

  /** Files on disk: referenced in place. */
  const addPaths = useCallback(
    async (paths: string[]) => {
      const sessionId = sid.current;
      const list = await run(() => api.attachmentInfo(paths));
      if (!list) return;
      updateAtts(sessionId, (p) => {
        const have = new Set(p.map((x) => x.att?.path));
        const fresh = list.filter((a) => !have.has(a.path)).map((att) => ({ key: uid(), name: att.name, mime: att.mime, size: att.size, att }));
        return [...p, ...fresh];
      });
    },
    [updateAtts],
  );

  const removeAtt = (key: string) =>
    updateAtts(session.id, (p) => {
      const x = p.find((a) => a.key === key);
      if (x?.preview) URL.revokeObjectURL(x.preview);
      return p.filter((a) => a.key !== key);
    });

  const pickFiles = async () => {
    const r = await openDialog({ multiple: true, directory: false, title: "选择附件" });
    if (!r) return;
    addPaths(Array.isArray(r) ? r : [r]);
  };

  // Files dragged onto the window (the native drop gives real paths).
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let live = true;
    let webview;
    try {
      webview = getCurrentWebview();
    } catch {
      return;
    }
    webview
      .onDragDropEvent((e) => {
        const t = e.payload.type;
        if (t === "enter" || t === "over") setDragOver(true);
        else if (t === "leave") setDragOver(false);
        else if (t === "drop") {
          setDragOver(false);
          if (e.payload.paths.length) addPaths(e.payload.paths);
        }
      })
      .then((u) => {
        if (live) unlisten = u;
        else u();
      })
      .catch(() => {});
    return () => {
      live = false;
      unlisten?.();
    };
  }, [addPaths]);

  // ---------- skills ----------
  const [skills, setSkills] = useState<Skill[] | null>(() => skillCache.get(session.id)?.list ?? null);
  const loadSkills = useCallback((force = false) => {
    const sessionId = sid.current;
    const c = skillCache.get(sessionId);
    if (c && !force && Date.now() - c.at < 30_000) {
      setSkills(c.list);
      return;
    }
    if (force || !c) setSkills(c?.list ?? null);
    api
      .skillList(sessionId)
      .then((list) => {
        skillCache.set(sessionId, { at: Date.now(), list });
        if (sid.current === sessionId) setSkills(list);
      })
      .catch(() => sid.current === sessionId && setSkills((s) => s ?? []));
  }, []);
  const [caret, setCaret] = useState(0);
  const [menuClosed, setMenuClosed] = useState(false);
  const [active, setActive] = useState(0);
  const firstWs = text.search(/\s/);
  const tokenEnd = firstWs < 0 ? text.length : firstWs;
  const menuOpen = !running && !menuClosed && text.startsWith("/") && caret >= 1 && caret <= tokenEnd;
  const query = menuOpen ? text.slice(1, caret) : "";
  const shownSkills = menuOpen ? filterSkills(skills ?? [], query) : [];
  const invoked = text.startsWith("/") ? skills?.find((s) => s.name === text.slice(1, tokenEnd)) : undefined;

  useEffect(() => {
    if (menuOpen) loadSkills();
  }, [menuOpen, loadSkills]);
  useEffect(() => setActive(0), [query]);

  const syncCaret = () => setCaret(input.current?.selectionStart ?? 0);
  const pickSkill = (s: Skill) => {
    const rest = text.slice(tokenEnd).replace(/^\s*/, "");
    const next = `/${s.name} ${rest}`;
    setText(next);
    sessionStorageSet(`draft.${session.id}`, next);
    const pos = s.name.length + 2;
    setCaret(pos);
    requestAnimationFrame(() => {
      input.current?.focus();
      input.current?.setSelectionRange(pos, pos);
    });
  };
  const openSkills = () => {
    const next = text.startsWith("/") ? text : text ? `/ ${text}` : "/";
    setText(next);
    setMenuClosed(false);
    setCaret(1);
    loadSkills(true);
    requestAnimationFrame(() => {
      input.current?.focus();
      input.current?.setSelectionRange(1, 1);
    });
  };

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
    setAttsState(draftAtts.get(session.id) ?? []);
    setMenuClosed(false);
    setSkills(skillCache.get(session.id)?.list ?? null);
  }, [session.id]);

  const uploading = atts.some((a) => !a.att);
  const canSend = !running && !uploading && (!!text.trim() || atts.length > 0);

  const send = async () => {
    const t = text.trim();
    if (!canSend) return;
    const sessionId = session.id;
    const sent = atts;
    setText("");
    sessionStorageSet(`draft.${sessionId}`, "");
    updateAtts(sessionId, () => []);
    stick.current = true;
    const ok = await run(() => api.sessionSend(sessionId, t, sent.map((a) => a.att!)));
    if (ok === undefined) {
      setText(t);
      updateAtts(sessionId, (p) => [...sent, ...p]);
    } else {
      for (const a of sent) if (a.preview) URL.revokeObjectURL(a.preview);
    }
  };

  const patch = async (p: { title?: string; model?: string; effort?: string; fast?: boolean; access?: Access }) => {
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

  // Every session runs with an explicit level; sessions from before that take
  // the Settings default (the backend stores it on their next turn).
  const settings = useStore((s) => s.settings);
  const effort = session.effort || defaultEffortOf(settings, session.agent);
  const { list: effortList, loading: effortsLoading, refresh: refreshEfforts } = useEffortList(session.agent, session.model ?? "");
  const levels = effortList?.levels ?? [];
  const effortOptions: PickerOption[] = levels.map((l) => ({ value: l.id, label: effortName(l.id), desc: l.desc || l.id }));
  if (!levels.some((l) => l.id === effort)) {
    effortOptions.push({ value: effort, label: effortName(effort), desc: effortList && !levels.length ? `${effort} · 该模型不支持思考强度` : `${effort} · 当前模型未列出` });
  }
  const effortModel = effortList?.model ? ` · ${effortList.model}` : "";
  const effortNote = effortsLoading ? (
    "正在获取可用等级…"
  ) : effortList?.error ? (
    <span className="warn" title={effortList.error}>未能获取官方列表，显示内置等级：{effortList.error}</span>
  ) : !levels.length ? (
    `该模型不支持思考强度${effortModel}`
  ) : (
    `来源：${effortList?.source}${effortModel}`
  );

  // Fast mode: Claude Code's `fastMode`, Codex's Fast service tier, or ACP `speed` option if exposed.
  const fast = session.fast ?? defaultFastOf(settings, session.agent);
  const fastUnsupported = effortList?.fast === false;
  const showFastBtn = session.agent !== "antigravity" || effortList?.fast === true;
  const fastTitle = [
    `快速模式：${fast ? "开" : "关"}`,
    session.agent === "claude"
      ? "Claude Code 快速模式：输出更快，按更高单价计费"
      : session.agent === "antigravity"
        ? "Antigravity 快速模式：使用更快的响应速度选项"
        : "Codex Fast 服务层级：约 2 倍速度，消耗更多用量",
    fastUnsupported ? `当前模型${effortList?.model ? `（${effortList.model}）` : ""}不支持快速模式，开启后 CLI 会按普通速度运行` : null,
    fast && session.fastState === "cooldown" ? "快速模式冷却中：额度用尽，暂以普通速度运行" : null,
    fast && session.fastState === "off" ? "上一轮 Claude Code 未启用快速模式（账户、模型或组织设置不支持）" : null,
  ]
    .filter(Boolean)
    .join("\n");

  const [addingDirs, setAddingDirs] = useState(false);

  return (
    <div className="chat">
      <div className="chat-head">
        <span className={`agent-badge ${session.agent}`}>{AGENT_SHORT[session.agent] ?? session.agent}</span>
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
        <button className="btn sm ghost" title="在主 Bot 中跟进，保留原会话" onClick={() => run(async () => {
          await bot({ op: "follow", sid: session.id });
          useStore.getState().showBot();
        })}>交给主 Bot</button>
        <button
          type="button"
          className="btn sm ghost chat-add-dir"
          disabled={running}
          title={running ? "会话运行中，完成后可添加工作目录" : "添加已有仓库、工作树或工作区作为本会话的工作目录（添加后不可移除）"}
          onClick={() => setAddingDirs(true)}
        >
          <Icon name="folder" size={13} /> 添加工作目录
        </button>
      </div>
      <ExtraDirsBar scopes={session.extraScopes ?? []} />
      {addingDirs && (
        <AddExtraDirsDialog
          session={session}
          onClose={() => setAddingDirs(false)}
          onAdded={() => {
            skillCache.delete(session.id);
            setSkills(null);
          }}
        />
      )}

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
            <div className="chat-empty-title">在 <b>{session.cwd}</b> 中与 {AGENT_LABEL[session.agent] ?? session.agent} 协作</div>
            <div className="muted">会话会通过本地 CLI 运行，修改的文件会显示在右侧。</div>
          </div>
        )}
        <FileLinkContext.Provider value={onFileLink}>
        {items.map((it, i) => (
          <ChatItemView
            key={it.id}
            item={it}
            fresh={i >= freshFrom}
            streaming={i === streamingAt}
            motion={motion}
            summary={summaries[it.id]}
            sessionId={session.id}
            canAnswer={it.kind === "question" && (it.question?.async ? i > lastUser : running)}
          />
        ))}
        </FileLinkContext.Provider>
        {running &&
          (motion.shimmer ? (
            <LiveStatus text={liveStatus(items)} since={since} />
          ) : (
            <div className="thinking"><span className="spinner" /> 正在工作…</div>
          ))}
      </div>

      <div className={`composer ${dragOver ? "drag-over" : ""}`}>
        {menuOpen && (
          <SkillMenu
            skills={skills}
            shown={shownSkills}
            active={active}
            onHover={setActive}
            onPick={pickSkill}
            onRefresh={() => loadSkills(true)}
          />
        )}
        {dragOver && <div className="drop-hint">松开以添加附件</div>}
        {invoked && !menuOpen && (
          <div className="skill-invoked" title={invoked.path}>
            <Icon name="zap" size={12} />
            将使用{invoked.kind === "skill" ? "技能" : "命令"} <b>/{invoked.name}</b>
            <span className="muted ellipsis">{SCOPE_LABEL[invoked.scope]} · {invoked.source}{invoked.description ? ` · ${invoked.description}` : ""}</span>
          </div>
        )}
        {atts.length > 0 && (
          <div className="att-row">
            {atts.map((a) => (
              <AttachmentChip key={a.key} att={a.att} name={a.name} mime={a.mime} size={a.size} preview={a.preview} pending={!a.att} onRemove={() => removeAtt(a.key)} />
            ))}
          </div>
        )}
        <textarea
          ref={input}
          value={text}
          placeholder={running ? "Agent 正在工作，完成后可继续发送…" : "输入消息，Enter 发送，Shift+Enter 换行；/ 调用技能，可粘贴图片或拖入文件"}
          onChange={(e) => {
            setText(e.target.value);
            setCaret(e.target.selectionStart ?? e.target.value.length);
            if (!e.target.value.startsWith("/") || e.target.value === "/") setMenuClosed(false);
            sessionStorageSet(`draft.${session.id}`, e.target.value);
          }}
          onSelect={syncCaret}
          onBlur={() => setMenuClosed(true)}
          onFocus={() => setMenuClosed(false)}
          onPaste={(e) => {
            const files = Array.from(e.clipboardData.files ?? []);
            if (!files.length) return;
            // Copying from an office document / spreadsheet also puts a picture
            // of it on the clipboard: paste the text then.
            if (e.clipboardData.getData("text/plain").trim() && e.clipboardData.getData("text/html").trim()) return;
            e.preventDefault();
            addBlobs(files);
          }}
          onKeyDown={(e) => {
            if (menuOpen && !e.nativeEvent.isComposing) {
              const n = shownSkills.length;
              if (e.key === "ArrowDown" && n) {
                e.preventDefault();
                setActive((a) => (a + 1) % n);
                return;
              }
              if (e.key === "ArrowUp" && n) {
                e.preventDefault();
                setActive((a) => (a - 1 + n) % n);
                return;
              }
              if ((e.key === "Enter" || e.key === "Tab") && !e.shiftKey && n) {
                e.preventDefault();
                pickSkill(shownSkills[Math.min(active, n - 1)]);
                return;
              }
              if (e.key === "Escape") {
                e.preventDefault();
                setMenuClosed(true);
                return;
              }
            }
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              send();
            }
          }}
          rows={3}
        />
        <div className="composer-bar">
          <button type="button" className="icon-btn" title="添加附件（也可粘贴图片或拖入文件）" disabled={running} onClick={pickFiles}>
            <Icon name="clip" size={15} />
          </button>
          <button type="button" className="icon-btn" title="技能与命令（输入 / 调出）" disabled={running} onClick={openSkills}>
            <Icon name="zap" size={15} />
          </button>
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
            icon="gauge"
            label={effortName(effort)}
            title={`思考强度：${effortName(effort)}（${effort}）`}
            heading="思考强度"
            options={effortOptions}
            value={effort}
            disabled={running}
            note={effortNote}
            onSelect={(v) => patch({ effort: v })}
            footer={[{ label: effortsLoading ? "正在刷新…" : "刷新可用等级", onClick: refreshEfforts }]}
          />
          {showFastBtn && (
            <button
              type="button"
              className={`icon-btn fast-btn${fast ? " on" : ""}${fast && (fastUnsupported || (session.fastState && session.fastState !== "on")) ? " degraded" : ""}`}
              title={fastTitle}
              aria-pressed={fast}
              disabled={running}
              onClick={() => patch({ fast: !fast })}
            >
              <Icon name="fast" size={14} />
            </button>
          )}
          <Picker
            label={ACCESS_LABEL[session.access]}
            title="操作权限"
            heading="操作权限"
            options={(Object.keys(ACCESS_LABEL) as Access[]).map((a) => ({ value: a, label: ACCESS_LABEL[a], desc: ACCESS_DESC[a] }))}
            value={session.access}
            disabled={running}
            onSelect={(v) => patch({ access: v as Access })}
          />
          <span
            className="muted small stats"
            title={`${session.turns} 轮 · ${(session.inputTokens + session.outputTokens).toLocaleString()} tokens${session.costUsd > 0 ? ` · $${session.costUsd.toFixed(3)}` : ""}`}
          >
            {session.turns} 轮 · <Odometer value={session.inputTokens + session.outputTokens} animate={motion.finale} /> tokens
            {session.costUsd > 0 && ` · $${session.costUsd.toFixed(3)}`}
          </span>
          <div className="grow" />
          {running ? (
            <button className="btn danger sm" onClick={() => run(() => api.sessionStop(session.id))}><Icon name="stop" size={13} /> 停止</button>
          ) : (
            <button className="btn primary sm" disabled={!canSend} title={uploading ? "附件处理中…" : undefined} onClick={send}><Icon name="send" size={13} /> 发送</button>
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
