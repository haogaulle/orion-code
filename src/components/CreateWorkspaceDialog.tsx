import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api } from "../lib/api";
import { linkedWorktrees, useStore } from "../lib/store";
import type { ItemSpec, Workspace, WorktreeEntry } from "../lib/types";
import { baseName, errMsg } from "../lib/util";
import { BranchPicker } from "./BranchPicker";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

/** Create a workspace, or (with `workspace`) add more repos to an existing one. */
export function CreateWorkspaceDialog({ onClose, preselect, workspace }: { onClose: () => void; preselect?: string[]; workspace?: Workspace }) {
  const { repos, settings, refresh, select, toast, worktrees, loadWorktrees, bumpGit } = useStore();
  /** Existing worktrees of a repo that can be moved into a workspace. */
  const adoptable = (repoId: string): WorktreeEntry[] => {
    const r = repos.find((x) => x.id === repoId);
    return r ? linkedWorktrees(r, worktrees[r.id]).filter((w) => !w.isMain && !w.workspace && w.exists && !w.locked) : [];
  };
  const [name, setName] = useState(workspace?.name ?? "");
  const [parent, setParent] = useState(settings?.workspaceRoot ?? "");
  const [specs, setSpecs] = useState<Record<string, ItemSpec>>(() =>
    Object.fromEntries((preselect ?? []).map((id) => [id, { repoId: id, branch: "ws/workspace", createBranch: true, base: null }])),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [filter, setFilter] = useState("");

  const slug = (name.trim() || "workspace").replace(/[^\w.\-一-龥]+/g, "-");
  const defaultBranch = `ws/${slug}`;

  const toggle = (id: string) => {
    const next = { ...specs };
    if (next[id]) delete next[id];
    else next[id] = { repoId: id, branch: defaultBranch, createBranch: true, base: null };
    setSpecs(next);
  };

  const setName2 = (v: string) => {
    const oldDefault = defaultBranch;
    setName(v);
    const nd = `ws/${(v.trim() || "workspace").replace(/[^\w.\-一-龥]+/g, "-")}`;
    setSpecs((s) => Object.fromEntries(Object.entries(s).map(([k, sp]) => [k, sp.createBranch && sp.branch === oldDefault ? { ...sp, branch: nd } : sp])));
  };

  const chosen = Object.values(specs);
  const used = new Set(workspace?.items.map((i) => i.repoId));
  const list = repos.filter((r) => r.name.toLowerCase().includes(filter.toLowerCase()));

  const submit = async () => {
    setBusy(true);
    setError("");
    try {
      if (workspace) {
        for (const s of chosen) await api.workspaceAddItem(workspace.id, s);
        await refresh();
        toast(`已添加 ${chosen.length} 个仓库`, "success");
      } else {
        const ws = await api.workspaceCreate({ name, parentDir: parent, items: chosen });
        await refresh();
        select({ kind: "workspace", id: ws.id });
        toast(`工作区「${ws.name}」已创建`, "success");
      }
      onClose();
    } catch (e) {
      setError(errMsg(e));
      await refresh();
    } finally {
      // Adopted worktrees moved: refresh the 工作树 list and views.
      if (chosen.some((c) => c.existing)) {
        await loadWorktrees();
        bumpGit();
      }
      setBusy(false);
    }
  };

  return (
    <Modal
      title={workspace ? `向「${workspace.name}」添加仓库` : "新建工作区"}
      width={760}
      onClose={() => !busy && onClose()}
      footer={
        <>
          <span className="muted grow">
            已选择 {chosen.length} 个仓库，每个仓库会在工作区目录下{chosen.some((c) => c.existing) ? "创建或移入" : "创建"}一个 git worktree
          </span>
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || !chosen.length || (!workspace && !name.trim()) || chosen.some((c) => (c.existing ? false : !c.branch.trim()))} onClick={submit}>
            {busy ? "创建中…" : workspace ? "添加" : "创建"}
          </button>
        </>
      }
    >
      {!workspace && (
        <div className="grid2">
          <div className="field">
            <div className="field-label">工作区名称</div>
            <input className="input" autoFocus value={name} placeholder="例如 feature-login" onChange={(e) => setName2(e.target.value)} />
          </div>
          <div className="field">
            <div className="field-label">存放位置</div>
            <div className="row">
              <input className="input" value={parent} onChange={(e) => setParent(e.target.value)} />
              <button className="btn" onClick={async () => { const p = await open({ directory: true }); if (typeof p === "string") setParent(p); }}>浏览…</button>
            </div>
          </div>
        </div>
      )}
      <div className="field">
        <div className="field-label row">
          <span className="grow">选择仓库</span>
          <input className="input sm" style={{ width: 200 }} placeholder="筛选…" value={filter} onChange={(e) => setFilter(e.target.value)} />
        </div>
        {repos.length === 0 && <div className="empty">还没有导入任何仓库</div>}
        <div className="ws-repo-list">
          {list.map((r) => {
            const on = !!specs[r.id];
            const disabled = used.has(r.id);
            return (
              <div key={r.id} className={`ws-repo ${on ? "on" : ""} ${disabled ? "disabled" : ""}`}>
                <label className="ws-repo-head">
                  <input type="checkbox" checked={on} disabled={disabled} onChange={() => toggle(r.id)} />
                  <Icon name="repo" size={14} />
                  <b>{r.name}</b>
                  <span className="muted ellipsis">{disabled ? "已在工作区中" : r.path}</span>
                </label>
                {on && (() => {
                  const spec = specs[r.id];
                  const own = adoptable(r.id);
                  const setSpec = (v: ItemSpec) => setSpecs({ ...specs, [r.id]: v });
                  return (
                    <>
                      {own.length > 0 && (
                        <div className="seg-tabs sm ws-source">
                          <button className={spec.existing ? "" : "on"} onClick={() => setSpec({ ...spec, existing: null })}>新建工作树</button>
                          <button className={spec.existing ? "on" : ""} onClick={() => setSpec({ ...spec, existing: spec.existing ?? own[0].path })}>使用已有工作树（{own.length}）</button>
                        </div>
                      )}
                      {spec.existing ? (
                        <div className="ws-existing">
                          <select className="input" value={spec.existing} onChange={(e) => setSpec({ ...spec, existing: e.target.value })}>
                            {own.map((w) => (
                              <option key={w.path} value={w.path}>{`${w.branch ?? `@${w.shortHead ?? ""}`}  —  ${baseName(w.path)}`}</option>
                            ))}
                          </select>
                          <div className="muted small">将通过 git worktree move 移入工作区目录，分支、未提交的改动和该工作树的 AI 会话都会保留。</div>
                        </div>
                      ) : (
                        <BranchPicker path={r.path} value={spec} defaultNew={defaultBranch} onChange={setSpec} />
                      )}
                    </>
                  );
                })()}
              </div>
            );
          })}
        </div>
      </div>
      {error && <div className="error-box pre-wrap">{error}</div>}
    </Modal>
  );
}
