import { useEffect, useRef, useState } from "react";
import { create } from "zustand";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import type { AgentKind, RepoChanges } from "../lib/types";
import { errMsg, uid } from "../lib/util";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

type Pending = { repo: RepoChanges; resolve: (msg: string | null) => void };

const useCommitDialog = create<{ current: Pending | null; set: (p: Pending | null) => void }>((set) => ({
  current: null,
  set: (p) => set({ current: p }),
}));

/** Ask for a commit message (typed, or written by an agent). Resolves to null on cancel. */
export function commitMessageDialog(repo: RepoChanges): Promise<string | null> {
  return new Promise((resolve) => useCommitDialog.getState().set({ repo, resolve }));
}

export function CommitDialogHost() {
  const { current, set } = useCommitDialog();
  if (!current) return null;
  return <CommitDialog key={current.repo.path} p={current} done={() => set(null)} />;
}

const AGENT_NAME: Record<AgentKind, string> = { claude: "Claude Code", codex: "Codex" };

/** The agent Settings picks for commit messages. */
export function commitAgentOf(s: { commitAgent?: string; defaultAgent: AgentKind } | null): AgentKind {
  const a = s?.commitAgent;
  if (a === "claude" || a === "codex") return a;
  return s?.defaultAgent === "codex" ? "codex" : "claude";
}

function CommitDialog({ p, done }: { p: Pending; done: () => void }) {
  const settings = useStore((s) => s.settings);
  const configured = commitAgentOf(settings);
  const [msg, setMsg] = useState("");
  const [agent, setAgent] = useState<AgentKind>(configured);
  const [task, setTask] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const taskRef = useRef<string | null>(null);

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
      const text = await api.commitMessageGenerate(id, p.repo.path, agent, agent === configured ? undefined : "");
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

  const close = (val: string | null) => {
    p.resolve(val);
    done();
  };

  const busy = task !== null;
  return (
    <Modal
      title={`提交 ${p.repo.name} 的全部改动`}
      onClose={() => close(null)}
      width={560}
      footer={
        <>
          <button className="btn" onClick={() => close(null)}>取消</button>
          <button className="btn primary" disabled={!msg.trim()} onClick={() => close(msg)}>提交</button>
        </>
      }
    >
      <div className="field-label">分支 {p.repo.branch ?? "(detached)"} · {p.repo.files.length} 个文件</div>
      <textarea
        className="input mono"
        rows={9}
        autoFocus
        style={{ width: "100%", resize: "vertical" }}
        value={msg}
        placeholder={busy ? `${AGENT_NAME[agent]} 正在阅读改动并撰写提交信息…` : "提交信息（可点下方「AI 生成」）"}
        onChange={(e) => setMsg(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && (e.ctrlKey || e.metaKey) && msg.trim() && close(msg)}
      />
      <div className="row" style={{ marginTop: 8 }}>
        {busy ? (
          <>
            <span className="spinner" />
            <span className="muted small">正在用 {AGENT_NAME[agent]} 生成…</span>
            <div className="grow" />
            <button className="btn sm" onClick={stop}><Icon name="stop" size={12} /> 停止</button>
          </>
        ) : (
          <>
            <button className="btn sm" onClick={generate} title={msg.trim() ? "生成的内容会替换当前输入" : undefined}>
              <Icon name="spark" size={13} /> AI 生成
            </button>
            <select className="input sm" style={{ width: "auto" }} value={agent} onChange={(e) => setAgent(e.target.value as AgentKind)} title="生成提交信息使用的 Agent">
              <option value="claude">Claude Code</option>
              <option value="codex">Codex</option>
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
