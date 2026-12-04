import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import type { ItemSpec, WorktreeEntry } from "../lib/types";
import { baseName, errMsg, normPath } from "../lib/util";
import { BranchPicker } from "./BranchPicker";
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
  const [touched, setTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const onSpec = (v: ItemSpec) => {
    setSpec(v);
    if (!touched) setPath(suggest(v.branch));
  };

  const submit = async () => {
    setBusy(true);
    setError("");
    try {
      const p = await api.worktreeAdd(repoPath, { path: path.trim(), branch: spec.branch, createBranch: spec.createBranch, base: spec.base });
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
            {"\n"}会原地加入工作区，不会移动；分支、未提交的改动和它自己的 AI 会话保持不变。{wt.workspaces.length ? `\n它已属于：${wt.workspaces.map((w) => w.name).join("、")}` : ""}
          </p>
        </>
      )}
    </Modal>
  );
}
