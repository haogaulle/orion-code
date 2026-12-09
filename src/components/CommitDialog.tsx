import { useEffect, useRef, useState } from "react";
import { create } from "zustand";
import { AGENT_KINDS, AGENT_LABEL, defaultAgentOf, isAgentKind } from "../lib/agents";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import type { AgentKind, ChangedFile, RepoChanges } from "../lib/types";
import { baseName, errMsg, STATUS_LETTER, uid } from "../lib/util";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

/** `files`: the paths to commit, or null for every change (`commitAll`). */
export type CommitChoice = { message: string; files: string[] | null };
type Pending = { id: number; repo: RepoChanges; only?: string[]; resolve: (c: CommitChoice | null) => void };

let nextCommitId = 1;

const useCommitDialog = create<{ current: Pending | null; set: (p: Pending | null) => void }>((set) => ({
  current: null,
  set: (p) => set({ current: p }),
}));

/**
 * Ask which files to commit and the message (typed, or written by an agent).
 * `only`: the files ticked at first; all when omitted. Resolves to null on cancel.
 */
export function commitMessageDialog(repo: RepoChanges, only?: string[]): Promise<CommitChoice | null> {
  return new Promise((resolve) => useCommitDialog.getState().set({ id: nextCommitId++, repo, only, resolve }));
}

/** The paths a commit of `f` must name: a rename takes its old path along. */
const commitPaths = (f: ChangedFile) => (f.oldPath ? [f.path, f.oldPath] : [f.path]);

export function CommitDialogHost() {
  const current = useCommitDialog((s) => s.current);
  const set = useCommitDialog((s) => s.set);
  if (!current) return null;
  return <CommitDialog key={current.id} p={current} done={() => set(null)} />;
}

/** The agent Settings picks for commit messages. */
export function commitAgentOf(s: { commitAgent?: string; defaultAgent: AgentKind } | null): AgentKind {
  const a = s?.commitAgent;
  if (isAgentKind(a)) return a;
  return defaultAgentOf(s);
}

function CommitDialog({ p, done }: { p: Pending; done: () => void }) {
  const settings = useStore((s) => s.settings);
  const configured = commitAgentOf(settings);
  const [msg, setMsg] = useState("");
  const [agent, setAgent] = useState<AgentKind>(configured);
  const [task, setTask] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const taskRef = useRef<string | null>(null);
  const all = p.repo.files;
  const [picked, setPicked] = useState<Set<string>>(() => new Set(p.only ? all.filter((f) => p.only!.includes(f.path)).map((f) => f.path) : all.map((f) => f.path)));
  const everything = picked.size === all.length;
  // null means every change, which keeps the plain `git add -A` commit.
  const selection = (): string[] | null => (everything ? null : all.filter((f) => picked.has(f.path)).flatMap(commitPaths));
  const toggle = (path: string) =>
    setPicked((s) => {
      const n = new Set(s);
      if (!n.delete(path)) n.add(path);
      return n;
    });

  // Never leave an agent running after the dialog is gone.
  useEffect(() => () => {
    if (taskRef.current) api.commitMessageCancel(taskRef.current).catch(() => {});
  }, []);

  const generate = async () => {
    const id = uid();
    taskRef.current = id;
    setTask(id);
    setErr("");
    try {
      // The configured model belongs to the configured agent; another agent uses its CLI default.
      const text = await api.commitMessageGenerate(id, p.repo.path, agent, agent === configured ? undefined : "", selection() ?? undefined);
      if (taskRef.current === id) setMsg(text);
    } catch (e) {
      if (taskRef.current === id) setErr(errMsg(e));
    } finally {
      if (taskRef.current === id) {
        taskRef.current = null;
        setTask(null);
      }
    }
  };

  const stop = () => {
    const id = taskRef.current;
    taskRef.current = null;
    setTask(null);
    if (id) api.commitMessageCancel(id).catch(() => {});
  };

  const close = (val: CommitChoice | null) => {
    p.resolve(val);
    done();
  };

  const busy = task !== null;
  const canCommit = !!msg.trim() && picked.size > 0;
  const submit = () => canCommit && close({ message: msg, files: selection() });
  return (
    <Modal
      title={`提交 ${p.repo.name} 的改动`}
      onClose={() => close(null)}
      width={560}
      footer={
        <>
          <button className="btn" onClick={() => close(null)}>取消</button>
          <button className="btn primary" disabled={!canCommit} onClick={submit}>
            {everything ? "提交" : `提交 ${picked.size} 个文件`}
          </button>
        </>
      }
    >
      <div className="field-label row">
        <label className="row" style={{ gap: 6, cursor: "pointer" }}>
          <input
            type="checkbox"
            checked={everything}
            ref={(el) => { if (el) el.indeterminate = picked.size > 0 && !everything; }}
            onChange={() => setPicked(everything ? new Set() : new Set(all.map((f) => f.path)))}
          />
          已选 {picked.size} / {all.length} 个文件
        </label>
        <div className="grow" />
        <span className="muted">分支 {p.repo.branch ?? "(detached)"}</span>
      </div>
      <div className="commit-files">
        {all.map((f) => (
          <label key={f.path} className="file-row" title={f.oldPath ? `${f.oldPath} → ${f.path}` : f.path}>
            <input type="checkbox" checked={picked.has(f.path)} onChange={() => toggle(f.path)} />
            <span className={`st st-${f.status}`}>{STATUS_LETTER[f.status] ?? "?"}</span>
            <span className="file-name ellipsis">{baseName(f.path)}</span>
            <span className="file-dir ellipsis">{f.path.includes("/") ? f.path.slice(0, f.path.lastIndexOf("/")) : ""}</span>
            <span className="file-stat">
              {f.additions > 0 && <span className="add">+{f.additions}</span>}
              {f.deletions > 0 && <span className="del">-{f.deletions}</span>}
            </span>
          </label>
        ))}
      </div>
      <textarea
        className="input mono"
        rows={9}
        autoFocus
        style={{ width: "100%", resize: "vertical" }}
        value={msg}
        placeholder={busy ? `${AGENT_LABEL[agent]} 正在阅读改动并撰写提交信息…` : "提交信息（可点下方「AI 生成」）"}
        onChange={(e) => setMsg(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && (e.ctrlKey || e.metaKey) && submit()}
      />
      <div className="row" style={{ marginTop: 8 }}>
        {busy ? (
          <>
            <span className="spinner" />
            <span className="muted small">正在用 {AGENT_LABEL[agent]} 生成…</span>
            <div className="grow" />
            <button className="btn sm" onClick={stop}><Icon name="stop" size={12} /> 停止</button>
          </>
        ) : (
          <>
            <button className="btn sm" onClick={generate} disabled={picked.size === 0} title={msg.trim() ? "按所选文件生成，会替换当前输入" : "按所选文件生成"}>
              <Icon name="spark" size={13} /> AI 生成
            </button>
            <select className="input sm" style={{ width: "auto" }} value={agent} onChange={(e) => setAgent(e.target.value as AgentKind)} title="生成提交信息使用的 Agent">
              {AGENT_KINDS.map((a) => <option key={a} value={a}>{AGENT_LABEL[a]}</option>)}
            </select>
            <div className="grow" />
            <span className="muted small">Ctrl+Enter 提交</span>
          </>
        )}
      </div>
      {err && <div className="error-box">{err}</div>}
    </Modal>
  );
}
