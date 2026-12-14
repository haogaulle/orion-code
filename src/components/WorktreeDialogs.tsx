import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api } from "../lib/api";
import { scopeKey, useStore } from "../lib/store";
import { dirtyCount, useFiles } from "../lib/files";
import type { ItemSpec, WorktreeEntry } from "../lib/types";
import { baseName, effectiveWorkDir, errMsg, normPath, relTo, samePath } from "../lib/util";
import { BranchPicker } from "./BranchPicker";
import { confirmOk } from "./Dialogs";
import { Modal } from "./Modal";

export function parentDir(p: string) {
  const n = normPath(p);
  const i = n.lastIndexOf("/");
  return i > 0 ? n.slice(0, i) : n;
}

export const slugify = (s: string) => s.replace(/[^\w.\-一-龥]+/g, "-").replace(/^-+|-+$/g, "") || "worktree";

export type WorktreePreset = Pick<ItemSpec, "branch" | "createBranch" | "base">;

/**
 * Create a standalone worktree. `repoPath` is any worktree of the repository;
 * `mainPath` (the main worktree) decides the default location
 * `<parent>/<name>.worktrees/<branch>`.
 */
export function AddWorktreeDialog({ repoPath, mainPath, preset, onClose, onDone }: {
  repoPath: string;
  mainPath: string;
  preset?: WorktreePreset;
  onClose: () => void;
  onDone: (path: string) => void;
}) {
  const [spec, setSpec] = useState<ItemSpec>({ repoId: "", branch: "wt/feature", createBranch: true, base: null, ...preset });
  const root = `${parentDir(mainPath)}/${baseName(mainPath)}.worktrees`;
  const suggest = (branch: string) => `${root}/${slugify(branch)}`;
  const [path, setPath] = useState(() => suggest(spec.branch));
  const [workDir, setWorkDir] = useState("");
  const [touched, setTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const onSpec = (v: ItemSpec) => {
    setSpec(v);
    if (!touched) setPath(suggest(v.branch));
  };

  const browseWorkDir = async () => {
    const start = workDir.trim() ? effectiveWorkDir(repoPath, workDir) : repoPath;
    const p = await open({ directory: true, defaultPath: start });
    if (typeof p !== "string") return;
    const rel = relTo(repoPath, p);
    if (rel === null) {
      setError(`所选目录不在仓库目录内：${normPath(p)}`);
      return;
    }
    setError("");
    setWorkDir(rel);
  };

  const submit = async () => {
    setBusy(true);
    setError("");
    try {
      const p = await api.worktreeAdd(repoPath, {
        path: path.trim(),
        branch: spec.branch,
        createBranch: spec.createBranch,
        base: spec.base,
        workDir: workDir.trim() || null,
      });
      useStore.getState().toast(`工作树已创建：${p}`, "success");
      onDone(p);
      onClose();
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title="新建工作树"
      width={640}
      onClose={() => !busy && onClose()}
      footer={
        <>
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || !spec.branch.trim() || !path.trim()} onClick={submit}>{busy ? "创建中…" : "创建"}</button>
        </>
      }
    >
      <div className="field">
        <div className="field-label">分支</div>
        <BranchPicker path={repoPath} value={spec} defaultNew="wt/feature" onChange={onSpec} />
      </div>
      <div className="field">
        <div className="field-label">目录</div>
        <div className="row">
          <input className="input mono" value={path} onChange={(e) => { setTouched(true); setPath(e.target.value); }} />
          <button className="btn" onClick={async () => {
            const p = await open({ directory: true, defaultPath: parentDir(path) });
            if (typeof p === "string") { setTouched(true); setPath(normPath(p)); }
          }}>浏览…</button>
        </div>
        <div className="muted small" style={{ marginTop: 4 }}>目录必须不存在或为空；之后可以把它「加入工作区」（原地引用，不移动）。</div>
      </div>
      <div className="field">
        <div className="field-label">工作目录（可选，相对工作树根目录）</div>
        <div className="row">
          <input
            className="input mono"
            value={workDir}
            placeholder="留空默认使用工作树根目录，例如 services/payment"
            onChange={(e) => { setError(""); setWorkDir(e.target.value); }}
          />
          <button className="btn" onClick={browseWorkDir}>浏览…</button>
        </div>
        <div className="muted small" style={{ marginTop: 4 }}>适用于大型单仓：指定子目录后，AI 会话、文件视图、终端及工作区引用均聚焦于此目录，创建后可随时修改。</div>
      </div>
      {error && <div className="error-box pre-wrap">{error}</div>}
    </Modal>
  );
}

/** Set, modify, or reset a linked worktree's working directory (relative to the worktree root). */
export function WorkDirDialog({ wt, onClose, onSubmit }: {
  wt: WorktreeEntry;
  onClose: () => void;
  onSubmit: (workDir: string | null) => Promise<boolean | void>;
}) {
  const [workDir, setWorkDir] = useState(wt.workDir ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const hasRunning = useStore((s) =>
    s.sessions.some((x) => x.status === "running" && x.scope.kind === "worktree" && samePath(x.scope.id, wt.path)),
  );
  const unsaved = useFiles((s) => dirtyCount(s.scopes[scopeKey({ kind: "worktree", id: wt.path })]));

  const browse = async () => {
    const start = workDir.trim() && wt.workDirExists ? effectiveWorkDir(wt.path, workDir) : wt.path;
    const p = await open({ directory: true, defaultPath: start });
    if (typeof p !== "string") return;
    const rel = relTo(wt.path, p);
    if (rel === null) {
      setError(`所选目录必须位于该工作树内：${wt.path}`);
      return;
    }
    setError("");
    setWorkDir(rel);
  };

  const apply = async (next: string | null) => {
    if (unsaved > 0) {
      const ok = await confirmOk({
        title: "存在未保存的文件",
        message: `该工作树的编辑器中有 ${unsaved} 个未保存的文件，修改工作目录会重新加载文件视图并丢弃未保存的修改。是否继续？`,
        danger: true,
        okText: "继续修改",
      });
      if (!ok) return;
    }
    setBusy(true);
    setError("");
    try {
      const ok = await onSubmit(next);
      if (ok !== false) onClose();
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  const cleaned = workDir.trim().replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
  const preview = effectiveWorkDir(wt.path, cleaned);

  return (
    <Modal
      title="设置工作目录"
      width={600}
      onClose={() => !busy && onClose()}
      footer={
        <>
          {wt.workDir && (
            <button className="btn" disabled={busy || hasRunning} onClick={() => apply(null)}>
              恢复为根目录
            </button>
          )}
          <div className="grow" />
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || hasRunning} onClick={() => apply(cleaned || null)}>
            {busy ? "保存中…" : "保存"}
          </button>
        </>
      }
    >
      <div className="field">
        <div className="field-label">工作树根目录</div>
        <div className="mono small muted pre-wrap">{wt.path}</div>
      </div>
      <div className="field">
        <div className="field-label">工作目录（相对工作树根目录，留空表示根目录）</div>
        <div className="row">
          <input
            className="input mono"
            autoFocus
            value={workDir}
            placeholder="例如 services/payment 或 packages/web"
            onChange={(e) => { setError(""); setWorkDir(e.target.value); }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !busy && !hasRunning) apply(cleaned || null);
            }}
          />
          <button className="btn" disabled={busy} onClick={browse}>浏览…</button>
        </div>
        <div className="hint mono">生效路径：{preview}</div>
      </div>
      <div className="muted small pre-wrap">
        修改后将同步作用于该工作树的 AI 会话（已有会话续聊自动迁移上下文）、文件视图、终端默认目录与外部打开目录。
        {wt.workspaces.length > 0 && `\n已加入的工作区「${wt.workspaces.map((x) => x.name).join("」「")}」也会同步继承此工作目录，并自动更新 AGENTS.md / CLAUDE.md / .code-workspace。`}
      </div>
      {hasRunning && <div className="error-box">该工作树有正在运行的 AI 会话，请等待本轮结束后再修改工作目录。</div>}
      {error && <div className="error-box pre-wrap">{error}</div>}
    </Modal>
  );
}

/** Pick a workspace to add a worktree to; it stays where it is. */
export function AddToWorkspaceDialog({ wt, onClose, onSubmit }: { wt: WorktreeEntry; onClose: () => void; onSubmit: (wsId: string) => Promise<void> }) {
  const workspaces = useStore((s) => s.workspaces).filter((w) => !wt.workspaces.some((x) => x.id === w.id));
  const [wsId, setWsId] = useState(workspaces[0]?.id ?? "");
  const [busy, setBusy] = useState(false);
  const ws = workspaces.find((w) => w.id === wsId);
  return (
    <Modal
      title="加入工作区"
      width={520}
      onClose={() => !busy && onClose()}
      footer={
        <>
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || !ws} onClick={async () => { setBusy(true); await onSubmit(wsId); setBusy(false); onClose(); }}>
            {busy ? "加入中…" : "加入"}
          </button>
        </>
      }
    >
      {workspaces.length === 0 ? (
        <div className="empty">{wt.workspaces.length ? "它已在所有工作区中" : "还没有工作区，请先新建一个工作区"}</div>
      ) : (
        <>
          <div className="field">
            <div className="field-label">目标工作区</div>
            <select className="input" value={wsId} onChange={(e) => setWsId(e.target.value)}>
              {workspaces.map((w) => <option key={w.id} value={w.id}>{w.name}</option>)}
            </select>
          </div>
          <p className="muted small pre-wrap">
            {wt.path}
            {wt.workDir ? `\n工作目录：${wt.workDir}（加入后工作区将自动继承此工作目录）` : ""}
            {"\n"}会原地加入工作区，不会移动；分支、未提交的改动和它自己的 AI 会话保持不变。{wt.workspaces.length ? `\n它已属于：${wt.workspaces.map((w) => w.name).join("、")}` : ""}
          </p>
        </>
      )}
    </Modal>
  );
}
