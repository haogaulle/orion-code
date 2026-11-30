import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { ItemSpec, Repo, WorktreeAction, WorktreeEntry } from "../lib/types";
import { baseName, errMsg, normPath } from "../lib/util";
import { BranchPicker } from "../components/BranchPicker";
import { MenuItem, openMenu } from "../components/ContextMenu";
import { confirmDialog, promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { Modal } from "../components/Modal";
import { OpenWith } from "../components/OpenWith";
import { useOverview } from "./RepoView";

/** Manage every `git worktree` of a repository (including ones created outside Orion Code). */
export function WorktreesView({ repo, onHistory }: { repo: Repo; onHistory: (path: string) => void }) {
  const gitTick = useStore((s) => s.gitTick);
  const [list, setList] = useState<WorktreeEntry[] | null>(null);
  const [error, setError] = useState("");
  const [adding, setAdding] = useState(false);
  const [adopting, setAdopting] = useState<WorktreeEntry | null>(null);

  const load = useCallback(async () => {
    try {
      setList(await api.worktreeList(repo.id));
      setError("");
    } catch (e) {
      setError(errMsg(e));
    }
  }, [repo.id]);

  useEffect(() => {
    load();
  }, [load, gitTick]);

  /** Run an action, then refresh worktrees, git views and (workspace membership may change) the app state. */
  const act = async (action: WorktreeAction) => {
    const r = await run(() => api.worktreeAction(repo.id, action));
    if (r !== undefined) useStore.getState().toast(r, r.includes("未删除") ? "info" : "success");
    useStore.getState().bumpGit();
    if (action.op === "remove" || action.op === "adoptToWorkspace") await useStore.getState().refresh();
    await load();
  };

  const stale = list?.filter((w) => w.prunable).length ?? 0;

  return (
    <div className="col fill">
      <div className="history-toolbar">
        <span className="muted small grow">
          {list ? `共 ${list.length} 个工作树` : "加载中…"}
          {stale > 0 && <span className="pill warn" style={{ marginLeft: 8 }}>{stale} 个失效</span>}
        </span>
        <button className="btn sm" onClick={() => setAdding(true)}><Icon name="plus" size={13} /> 新建工作树</button>
        <button className="btn sm" title="git worktree prune：清理目录已被删除的工作树记录" onClick={() => act({ op: "prune" })}><Icon name="trash" size={13} /> 清理失效</button>
        <button className="btn sm" title="git worktree repair：手动移动过目录后修复链接" onClick={() => act({ op: "repair" })}><Icon name="link" size={13} /> 修复链接</button>
        <button className="icon-btn" title="刷新" onClick={load}><Icon name="refresh" size={14} /></button>
      </div>
      {error && <div className="error-box pre-wrap">{error}</div>}
      <div className="trees">
        {list?.map((w) => (
          <WorktreeCard key={w.path} repo={repo} wt={w} act={act} onHistory={() => onHistory(w.path)} onAdopt={() => setAdopting(w)} />
        ))}
      </div>
      {adding && <AddWorktreeDialog repo={repo} onClose={() => setAdding(false)} onDone={load} />}
      {adopting && <AdoptDialog wt={adopting} onClose={() => setAdopting(null)} onSubmit={(wsId) => act({ op: "adoptToWorkspace", path: adopting.path, workspaceId: wsId })} />}
    </div>
  );
}

function WorktreeCard({ repo, wt, act, onHistory, onAdopt }: {
  repo: Repo;
  wt: WorktreeEntry;
  act: (a: WorktreeAction) => Promise<void>;
  onHistory: () => void;
  onAdopt: () => void;
}) {
  const select = useStore((s) => s.select);
  const o = useOverview(wt.exists ? wt.path : "");
  const fixed = wt.isMain || wt.isRepoRoot;
  const label = wt.isRepoRoot ? repo.name : baseName(wt.path);

  const remove = async () => {
    const r = await confirmDialog({
      title: "删除工作树",
      message: `删除工作树「${label}」？\n${wt.path}${wt.workspace ? `\n\n它属于工作区「${wt.workspace.name}」，删除后也会从该工作区移除。` : ""}`,
      danger: true,
      okText: "删除",
      checkboxes: [
        `强制删除（丢弃未提交的改动${wt.locked ? "，并忽略锁定" : ""}）`,
        wt.branch ? `同时删除分支 ${wt.branch}` : false,
      ],
    });
    if (r.ok) await act({ op: "remove", path: wt.path, force: r.checks[0], deleteBranch: !!wt.branch && r.checks[1] });
  };

  const lock = async () => {
    const reason = await promptDialog({ title: "锁定工作树", label: "锁定原因（可选）", placeholder: "例如：位于移动硬盘上", allowEmpty: true, okText: "锁定" });
    if (reason !== null) await act({ op: "lock", path: wt.path, reason });
  };

  const move = async () => {
    const to = await promptDialog({ title: "移动工作树", label: "新目录（绝对路径，必须不存在或为空）", initial: wt.path, okText: "移动" });
    if (to && normPath(to) !== normPath(wt.path)) await act({ op: "move", path: wt.path, newPath: to.trim() });
  };

  const menu: MenuItem[] = [
    { label: "查看分支与历史", disabled: !wt.exists, onClick: onHistory },
    ...(wt.workspace ? [{ label: `前往工作区「${wt.workspace.name}」`, onClick: () => select({ kind: "workspace", id: wt.workspace!.id }) }] : []),
    { separator: true },
    wt.locked
      ? { label: "解锁", onClick: () => act({ op: "unlock", path: wt.path }) }
      : { label: "锁定…", disabled: wt.isMain, onClick: lock },
    { label: "移动…", disabled: fixed || !!wt.workspace || !wt.exists, onClick: move },
    { label: "移入工作区…", disabled: fixed || !!wt.workspace || !wt.exists || wt.locked, onClick: onAdopt },
    { separator: true },
    { label: wt.exists ? "删除工作树…" : "删除失效记录", danger: true, disabled: fixed, onClick: remove },
  ];

  return (
    <div className="tree-card">
      <div className="tree-card-head">
        <Icon name={wt.isMain ? "repo" : "branch"} size={15} />
        <b className="ellipsis" title={wt.path}>{label}</b>
        {wt.isMain && <span className="pill">主工作树</span>}
        {wt.isRepoRoot && !wt.isMain && <span className="pill">仓库目录</span>}
        <span className="pill" title={wt.head ?? ""}>
          <Icon name="branch" size={12} /> {o?.branch ?? wt.branch ?? `detached ${wt.shortHead ?? ""}`}
        </span>
        {o && o.changes > 0 && <span className="pill warn">{o.changes} 处改动</span>}
        {o && (o.ahead > 0 || o.behind > 0) && <span className="pill">↑{o.ahead} ↓{o.behind}</span>}
        {o?.state && <span className="pill warn">{o.state}</span>}
        {wt.locked && <span className="pill warn" title={wt.lockReason ?? ""}>已锁定{wt.lockReason ? `：${wt.lockReason}` : ""}</span>}
        {(wt.prunable || !wt.exists) && <span className="pill danger" title={wt.prunableReason ?? ""}>目录不存在</span>}
        {wt.workspace && <span className="pill" title="属于 Orion 工作区"><Icon name="workspace" size={12} /> {wt.workspace.name}</span>}
        <div className="grow" />
        <button className="icon-btn" onClick={(e) => openMenu(e, menu)}><Icon name="more" size={15} /></button>
      </div>
      <div className="muted mono small ellipsis" title={wt.path}>{wt.path}</div>
      {o?.lastSubject && <div className="small ellipsis">最近提交：{o.lastSubject}</div>}
      {wt.exists && (
        <div className="row gap">
          <OpenWith path={wt.path} compact />
          <button className="btn sm" onClick={onHistory}><Icon name="history" size={13} /> 历史</button>
        </div>
      )}
    </div>
  );
}

function parentDir(p: string) {
  const n = normPath(p);
  const i = n.lastIndexOf("/");
  return i > 0 ? n.slice(0, i) : n;
}

const slugify = (s: string) => s.replace(/[^\w.\-一-龥]+/g, "-").replace(/^-+|-+$/g, "") || "worktree";

function AddWorktreeDialog({ repo, onClose, onDone }: { repo: Repo; onClose: () => void; onDone: () => void }) {
  const [spec, setSpec] = useState<ItemSpec>({ repoId: repo.id, branch: "wt/feature", createBranch: true, base: null });
  const root = `${parentDir(repo.path)}/${repo.name}.worktrees`;
  const suggest = (b: string, isNew: boolean) => {
    // For a remote branch (origin/x) the local branch – and folder – is "x".
    const local = !isNew && b.includes("/") ? b.slice(b.indexOf("/") + 1) : b;
    return `${root}/${slugify(local)}`;
  };
  const [path, setPath] = useState(() => suggest(spec.branch, true));
  const [touched, setTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const onSpec = (v: ItemSpec) => {
    setSpec(v);
    if (!touched) setPath(suggest(v.branch, v.createBranch));
  };

  const submit = async () => {
    setBusy(true);
    setError("");
    try {
      const p = await api.worktreeAdd(repo.id, { path: path.trim(), branch: spec.branch, createBranch: spec.createBranch, base: spec.base });
      useStore.getState().toast(`工作树已创建：${p}`, "success");
      useStore.getState().bumpGit();
      onDone();
      onClose();
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title={`为「${repo.name}」新建工作树`}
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
        <BranchPicker repo={repo} value={spec} defaultNew="wt/feature" onChange={onSpec} />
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
        <div className="muted small" style={{ marginTop: 4 }}>目录必须不存在或为空；该工作树不属于任何工作区，可稍后「移入工作区」。</div>
      </div>
      {error && <div className="error-box pre-wrap">{error}</div>}
    </Modal>
  );
}

function AdoptDialog({ wt, onClose, onSubmit }: { wt: WorktreeEntry; onClose: () => void; onSubmit: (wsId: string) => Promise<void> }) {
  const workspaces = useStore((s) => s.workspaces);
  const [wsId, setWsId] = useState(workspaces[0]?.id ?? "");
  const [busy, setBusy] = useState(false);
  const ws = workspaces.find((w) => w.id === wsId);
  return (
    <Modal
      title="移入工作区"
      width={520}
      onClose={() => !busy && onClose()}
      footer={
        <>
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || !ws} onClick={async () => { setBusy(true); await onSubmit(wsId); setBusy(false); onClose(); }}>
            {busy ? "移动中…" : "移入"}
          </button>
        </>
      }
    >
      {workspaces.length === 0 ? (
        <div className="empty">还没有工作区，请先新建一个工作区</div>
      ) : (
        <>
          <div className="field">
            <div className="field-label">目标工作区</div>
            <select className="input" value={wsId} onChange={(e) => setWsId(e.target.value)}>
              {workspaces.map((w) => <option key={w.id} value={w.id}>{w.name}</option>)}
            </select>
          </div>
          <p className="muted small pre-wrap">
            将通过 git worktree move 把
            {"\n"}{wt.path}
            {"\n"}移动到工作区目录 {ws?.path ?? ""} 下，分支与未提交的改动保持不变。
          </p>
        </>
      )}
    </Modal>
  );
}
