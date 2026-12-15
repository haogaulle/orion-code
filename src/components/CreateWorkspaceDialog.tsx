import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api } from "../lib/api";
import { linkedWorktrees, useStore } from "../lib/store";
import type { ItemSpec, Repo, Workspace } from "../lib/types";
import { baseName, errMsg, formatWorkDirsSummary, normPath, samePath } from "../lib/util";
import { BranchPicker } from "./BranchPicker";
import { Icon } from "./Icon";
import { Modal } from "./Modal";
import { commitWorkDirDraft, parentDir, slugify, WorkDirsEditor } from "./WorktreeDialogs";

/** Where a new worktree goes when no folder is given (the backend makes it unique if taken). */
const defaultWorktreePath = (repo: Repo, branch: string) => `${parentDir(repo.path)}/${baseName(repo.path)}.worktrees/${slugify(branch)}`;

/**
 * Create a workspace, or (with `workspace`) add members to an existing one. A workspace only refers
 * to its members: a new worktree is created wherever chosen, and existing worktrees or the
 * repository folder itself are used where they are.
 */
export function CreateWorkspaceDialog({ onClose, preselect, workspace }: { onClose: () => void; preselect?: string[]; workspace?: Workspace }) {
  const repos = useStore((s) => s.repos);
  const refresh = useStore((s) => s.refresh);
  const select = useStore((s) => s.select);
  const toast = useStore((s) => s.toast);
  const worktrees = useStore((s) => s.worktrees);
  const loadWorktrees = useStore((s) => s.loadWorktrees);
  const bumpGit = useStore((s) => s.bumpGit);
  const members = workspace?.items ?? [];
  /** Working trees of a repo that can be used in place: the repository folder, then its linked worktrees. */
  const usable = (r: Repo): { path: string; label: string; workDirs: string[] }[] =>
    [
      { path: r.path, label: `仓库目录 — ${r.path}`, workDirs: [] },
      ...linkedWorktrees(r, worktrees[r.id])
        .filter((w) => w.exists && !w.prunable)
        .map((w) => {
          const summary = formatWorkDirsSummary(w.workDirs);
          return {
            path: w.path,
            label: `${w.branch ?? `@${w.shortHead ?? ""}`}${summary ? ` [${summary}]` : ""} — ${w.path}`,
            workDirs: w.workDirs ?? [],
          };
        }),
    ].filter((o) => !members.some((m) => samePath(m.path, o.path)));
  const [name, setName] = useState(workspace?.name ?? "");
  const [specs, setSpecs] = useState<Record<string, ItemSpec>>(() =>
    Object.fromEntries((preselect ?? []).map((id) => [id, { repoId: id, branch: "ws/workspace", createBranch: true, base: null, workDirs: [] }])),
  );
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [filter, setFilter] = useState("");

  const wsSlug = (workspace?.name ?? name).trim() || "workspace";
  const defaultBranch = `ws/${wsSlug.replace(/[^\w.\-一-龥]+/g, "-")}`;

  const toggle = (id: string) => {
    const next = { ...specs };
    if (next[id]) delete next[id];
    else next[id] = { repoId: id, branch: defaultBranch, createBranch: true, base: null, workDirs: [] };
    setSpecs(next);
  };

  const setName2 = (v: string) => {
    const oldDefault = defaultBranch;
    setName(v);
    const nd = `ws/${(v.trim() || "workspace").replace(/[^\w.\-一-龥]+/g, "-")}`;
    setSpecs((s) => Object.fromEntries(Object.entries(s).map(([k, sp]) => [k, sp.createBranch && sp.branch === oldDefault ? { ...sp, branch: nd } : sp])));
  };

  const chosen = Object.values(specs);
  const creates = chosen.filter((c) => !c.existing).length;
  const list = repos.filter((r) => r.name.toLowerCase().includes(filter.toLowerCase()));

  const submit = async () => {
    const prepared: ItemSpec[] = [];
    for (const s of chosen) {
      if (s.existing) {
        prepared.push(s);
        continue;
      }
      const r = repos.find((x) => x.id === s.repoId);
      const res = commitWorkDirDraft(r?.path ?? "", s.workDirs ?? [], drafts[s.repoId] ?? "");
      if (!res.ok) {
        setError(`${r ? `${r.name}：` : ""}${res.error}`);
        return;
      }
      prepared.push({ ...s, workDirs: res.dirs });
    }
    setBusy(true);
    setError("");
    try {
      if (workspace) {
        for (const s of prepared) await api.workspaceAddItem(workspace.id, s);
        await refresh();
        toast(`已添加 ${prepared.length} 个成员`, "success");
      } else {
        const ws = await api.workspaceCreate({ name, items: prepared });
        await refresh();
        select({ kind: "workspace", id: ws.id });
        toast(`工作区「${ws.name}」已创建`, "success");
      }
      onClose();
    } catch (e) {
      setError(errMsg(e));
      await refresh();
    } finally {
      // New worktrees appear in the 工作树 lists; members show a WS mark there.
      await loadWorktrees();
      bumpGit();
      setBusy(false);
    }
  };

  return (
    <Modal
      title={workspace ? `向「${workspace.name}」添加仓库或工作树` : "新建工作区"}
      width={760}
      onClose={() => !busy && onClose()}
      footer={
        <>
          <span className="muted grow">
            已选择 {chosen.length} 个{creates ? `，将新建 ${creates} 个工作树` : ""}；仓库和工作树都留在原位置，工作区只引用它们
          </span>
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || !chosen.length || (!workspace && !name.trim()) || chosen.some((c) => (c.existing ? false : !c.branch.trim()))} onClick={submit}>
            {busy ? (workspace ? "添加中…" : "创建中…") : workspace ? "添加" : "创建"}
          </button>
        </>
      }
    >
      {!workspace && (
        <div className="field">
          <div className="field-label">工作区名称</div>
          <input className="input" autoFocus value={name} placeholder="例如 feature-login" onChange={(e) => setName2(e.target.value)} />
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
            const inWs = members.filter((m) => m.repoId === r.id).length;
            return (
              <div key={r.id} className={`ws-repo ${on ? "on" : ""}`}>
                <label className="ws-repo-head">
                  <input type="checkbox" checked={on} onChange={() => toggle(r.id)} />
                  <Icon name="repo" size={14} />
                  <b>{r.name}</b>
                  <span className="muted ellipsis">{inWs ? `工作区中已有 ${inWs} 个 · ` : ""}{r.path}</span>
                </label>
                {on && (() => {
                  const spec = specs[r.id];
                  const own = usable(r);
                  const setSpec = (v: ItemSpec) => setSpecs((s) => ({ ...s, [r.id]: v }));
                  const pickedExisting = spec.existing ? own.find((w) => samePath(w.path, spec.existing!)) : undefined;
                  return (
                    <>
                      {own.length > 0 && (
                        <div className="seg-tabs sm ws-source">
                          <button className={spec.existing ? "" : "on"} onClick={() => setSpec({ ...spec, existing: null })}>新建工作树</button>
                          <button className={spec.existing ? "on" : ""} onClick={() => setSpec({ ...spec, existing: spec.existing ?? own[0].path })}>使用已有（{own.length}）</button>
                        </div>
                      )}
                      {spec.existing ? (
                        <div className="ws-existing">
                          <select className="input" value={spec.existing} onChange={(e) => setSpec({ ...spec, existing: e.target.value })}>
                            {own.map((w) => <option key={w.path} value={w.path}>{w.label}</option>)}
                          </select>
                          <div className="muted small">
                            {pickedExisting?.workDirs.length
                              ? `将自动继承工作目录：${pickedExisting.workDirs.join("、")}。原地使用，不移动，分支与已有会话保持不变。`
                              : "原地使用，不移动；分支、未提交的改动和它自己的 AI 会话都保持不变，也可以同时属于其他工作区。"}
                          </div>
                        </div>
                      ) : (
                        <>
                          <BranchPicker path={r.path} value={spec} defaultNew={defaultBranch} onChange={setSpec} />
                          <div className="row ws-existing">
                            <input
                              className="input mono"
                              value={spec.path ?? ""}
                              placeholder={`${defaultWorktreePath(r, spec.branch || "worktree")}（默认）`}
                              onChange={(e) => setSpec({ ...spec, path: e.target.value || null })}
                            />
                            <button className="btn" onClick={async () => {
                              const p = await open({ directory: true, defaultPath: parentDir(spec.path || defaultWorktreePath(r, spec.branch || "worktree")) });
                              if (typeof p === "string") setSpec({ ...spec, path: normPath(p) });
                            }}>浏览…</button>
                          </div>
                          <div className="ws-existing" style={{ marginTop: 6 }}>
                            <WorkDirsEditor
                              compact
                              basePath={r.path}
                              value={spec.workDirs ?? []}
                              onChange={(dirs) => setSpec({ ...spec, workDirs: dirs })}
                              draft={drafts[r.id] ?? ""}
                              onDraftChange={(v) => setDrafts((d) => ({ ...d, [r.id]: v }))}
                              disabled={busy}
                              onError={setError}
                            />
                          </div>
                        </>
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
