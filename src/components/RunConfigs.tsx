import { useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import { useTerms } from "../lib/terminal";
import type { AgentKind, Repo, RunConfig } from "../lib/types";
import { errMsg, normPath, uid } from "../lib/util";
import { MenuItem, openMenu } from "./ContextMenu";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

/**
 * One copy of a repository the view can run things in: the repository itself,
 * one of its worktrees, or its worktree inside a workspace. Run configurations
 * belong to the repository, so every copy runs the same commands in its own folder.
 */
export interface RunTarget {
  repo: Repo;
  /** Folder of this copy. */
  base: string;
  /** Shown next to the configuration name when a view has several targets (workspace). */
  label?: string;
}

const AGENT_NAME: Record<AgentKind, string> = { claude: "Claude Code", codex: "Codex" };

export function runCwd(base: string, cfg: RunConfig): string {
  return cfg.cwd ? `${normPath(base)}/${cfg.cwd}` : base;
}

/** Start a configuration in a new terminal tab of the scope (and show the terminal). */
export function startRun(termKey: string, t: RunTarget, cfg: RunConfig) {
  useTerms.getState().runTab(termKey, {
    cwd: runCwd(t.base, cfg),
    label: t.label ? `${cfg.name} · ${t.label}` : cfg.name,
    command: cfg.command,
  });
}

/** Menu entries that start each configuration of the targets. */
export function runMenuItems(termKey: string, targets: RunTarget[]): MenuItem[] {
  const multi = targets.length > 1;
  return targets.flatMap((t) =>
    t.repo.runConfigs.map((c) => ({
      label: `▶ ${multi && t.label ? `${t.label} · ` : ""}${c.name}`,
      onClick: () => startRun(termKey, t, c),
    })),
  );
}

/** "运行" in a view header: runs the only configuration, or lists them; also opens the editor. */
export function RunButton({ termKey, targets }: { termKey: string; targets: RunTarget[] }) {
  const [editing, setEditing] = useState<RunTarget | null>(null);
  const all = targets.flatMap((t) => t.repo.runConfigs.map((c) => ({ t, c })));
  const multi = targets.length > 1;

  const menu = (e: React.MouseEvent) => {
    const r = (e.currentTarget.closest(".run-btn") ?? e.currentTarget).getBoundingClientRect();
    const items: MenuItem[] = runMenuItems(termKey, targets);
    if (items.length) items.push({ separator: true });
    for (const t of targets) {
      items.push({ label: multi ? `编辑「${t.label ?? t.repo.name}」的运行命令…` : "编辑运行命令…", onClick: () => setEditing(t) });
    }
    openMenu({ clientX: r.left, clientY: r.bottom + 4, preventDefault: () => e.preventDefault(), stopPropagation: () => e.stopPropagation() }, items);
  };

  const main = (e: React.MouseEvent) => {
    if (all.length === 1) startRun(termKey, all[0].t, all[0].c);
    else if (all.length === 0 && targets.length === 1) setEditing(targets[0]);
    else menu(e);
  };

  if (!targets.length) return null;
  const title =
    all.length === 1
      ? `运行「${all[0].c.name}」\n${all[0].c.command}`
      : all.length
        ? "选择要运行的命令"
        : "还没有运行命令：点击配置（可让 AI 生成）";
  return (
    <>
      <div className="run-btn">
        <button className="btn sm" title={title} onClick={main} onContextMenu={menu}>
          <Icon name="play" size={13} /> {all.length === 1 ? all[0].c.name : "运行"}
        </button>
        <button className="btn sm run-caret" title="运行命令与配置" onClick={menu}>
          <Icon name="caret" size={13} />
        </button>
      </div>
      {editing && <RunConfigDialog repoId={editing.repo.id} genPath={editing.base} onClose={() => setEditing(null)} />}
    </>
  );
}

type Row = RunConfig;

/** Edit a repository's run configurations; "AI 生成" asks an agent to read the project and suggest them. */
export function RunConfigDialog({ repoId, genPath, onClose }: { repoId: string; genPath?: string; onClose: () => void }) {
  const repo = useStore((s) => s.repos.find((r) => r.id === repoId));
  const settings = useStore((s) => s.settings);
  const [rows, setRows] = useState<Row[]>(() => (repo?.runConfigs ?? []).map((c) => ({ ...c })));
  const [agent, setAgent] = useState<AgentKind>(settings?.defaultAgent === "codex" ? "codex" : "claude");
  const [task, setTask] = useState<string | null>(null);
  const [err, setErr] = useState("");
  const [note, setNote] = useState("");
  const [saving, setSaving] = useState(false);
  const taskRef = useRef<string | null>(null);
  const rowsRef = useRef(rows);
  rowsRef.current = rows;

  useEffect(() => () => {
    if (taskRef.current) api.runConfigCancel(taskRef.current).catch(() => {});
  }, []);

  if (!repo) return null;

  const patch = (i: number, p: Partial<Row>) => setRows((rs) => rs.map((r, j) => (j === i ? { ...r, ...p } : r)));
  const move = (i: number, d: number) =>
    setRows((rs) => {
      const j = i + d;
      if (j < 0 || j >= rs.length) return rs;
      const n = [...rs];
      [n[i], n[j]] = [n[j], n[i]];
      return n;
    });
  const add = () => setRows((rs) => [...rs, { id: "", name: "", command: "", cwd: "" }]);

  const generate = async () => {
    const id = uid();
    taskRef.current = id;
    setTask(id);
    setErr("");
    setNote("");
    try {
      const got = await api.runConfigGenerate(id, genPath || repo.path, agent);
      if (taskRef.current !== id) return;
      // Keep what the user has (they may have edited meanwhile) and add what is new.
      const kept = rowsRef.current.filter((r) => r.command.trim());
      const have = new Set(kept.map((r) => `${r.cwd}\n${r.command.trim()}`));
      const fresh = got.filter((g) => !have.has(`${g.cwd}\n${g.command.trim()}`));
      setRows([...kept, ...fresh]);
      setNote(fresh.length ? `已生成 ${fresh.length} 条命令，检查或修改后点「保存」` : "生成的命令都已在列表中");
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
    if (id) api.runConfigCancel(id).catch(() => {});
  };

  const save = async () => {
    setSaving(true);
    const r = await run(() => api.repoSetRunConfigs(repo.id, rows), "运行命令已保存");
    setSaving(false);
    if (r) {
      await useStore.getState().refresh();
      onClose();
    }
  };

  const busy = task !== null;
  return (
    <Modal
      title={`「${repo.name}」的运行命令`}
      onClose={onClose}
      width={640}
      footer={
        <>
          <button className="btn" onClick={onClose}>取消</button>
          <button className="btn primary" disabled={saving || busy} onClick={save}>保存</button>
        </>
      }
    >
      <div className="muted small" style={{ marginBottom: 10 }}>
        点击「运行」会新建一个终端，在对应目录中输入这些命令。命令保存在仓库上，它的工作树和所在的工作区也使用同一套命令，各自在自己的目录中运行。
      </div>
      <div className="run-rows">
        {rows.length === 0 && <div className="empty small">还没有运行命令：手动添加，或让 AI 阅读项目后生成</div>}
        {rows.map((r, i) => (
          <div key={i} className="run-row">
            <div className="run-row-head">
              <input className="input sm grow" placeholder="名称，如：开发服务器" value={r.name} onChange={(e) => patch(i, { name: e.target.value })} />
              <input className="input sm mono run-cwd" placeholder="目录（默认仓库根目录）" title="相对仓库根目录的子目录" value={r.cwd} onChange={(e) => patch(i, { cwd: e.target.value })} />
              <button className="icon-btn" title="上移" disabled={i === 0} onClick={() => move(i, -1)}><Icon name="up" size={13} /></button>
              <button className="icon-btn" title="下移" disabled={i === rows.length - 1} onClick={() => move(i, 1)}><Icon name="down" size={13} /></button>
              <button className="icon-btn" title="删除" onClick={() => setRows((rs) => rs.filter((_, j) => j !== i))}><Icon name="trash" size={13} /></button>
            </div>
            <textarea
              className="input mono"
              rows={Math.min(6, Math.max(1, r.command.split("\n").length))}
              placeholder="命令，如：npm run dev（多行时逐行执行）"
              value={r.command}
              onChange={(e) => patch(i, { command: e.target.value })}
            />
          </div>
        ))}
      </div>
      <div className="row" style={{ marginTop: 10, gap: 6 }}>
        <button className="btn sm" onClick={add} disabled={busy}><Icon name="plus" size={13} /> 添加命令</button>
        {busy ? (
          <>
            <span className="spinner" />
            <span className="muted small">{AGENT_NAME[agent]} 正在阅读项目…</span>
            <div className="grow" />
            <button className="btn sm" onClick={stop}><Icon name="stop" size={12} /> 停止</button>
          </>
        ) : (
          <>
            <button className="btn sm" onClick={generate} title="让 Agent 以只读方式阅读项目的构建文件与 README，生成启动命令（追加到列表中）">
              <Icon name="spark" size={13} /> AI 生成
            </button>
            <select className="input sm" style={{ width: "auto" }} value={agent} onChange={(e) => setAgent(e.target.value as AgentKind)} title="生成命令使用的 Agent">
              <option value="claude">Claude Code</option>
              <option value="codex">Codex</option>
            </select>
          </>
        )}
      </div>
      {note && !err && <div className="muted small" style={{ marginTop: 8 }}>{note}</div>}
      {err && <div className="error-box">{err}</div>}
    </Modal>
  );
}
