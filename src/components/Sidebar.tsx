import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { Repo, WorktreeEntry } from "../lib/types";
import { baseName, samePath } from "../lib/util";
import { MenuItem, openMenu } from "./ContextMenu";
import { CreateWorkspaceDialog } from "./CreateWorkspaceDialog";
import { Icon } from "./Icon";
import { ImportRepoDialog } from "./ImportRepoDialog";
import { SettingsDialog } from "./SettingsDialog";
import { AddWorktreeDialog } from "./WorktreeDialogs";

const COLLAPSED_KEY = "orion.wtCollapsed";

function loadCollapsed(): Set<string> {
  try {
    return new Set(JSON.parse(localStorage.getItem(COLLAPSED_KEY) ?? "[]"));
  } catch {
    return new Set();
  }
}

/** Linked worktrees of a repo: everything except the directory the repo was imported from. */
export function linkedWorktrees(repo: Repo, list: WorktreeEntry[] | undefined): WorktreeEntry[] {
  return (list ?? []).filter((w) => !w.isRepoRoot && !samePath(w.path, repo.path));
}

export function Sidebar() {
  const { repos, workspaces, sessions, selection, select } = useStore();
  const [dialog, setDialog] = useState<"import" | "workspace" | "settings" | null>(null);
  const [addingWt, setAddingWt] = useState<Repo | null>(null);
  const [filter, setFilter] = useState("");

  const running = (kind: "repo" | "workspace", id: string) =>
    sessions.some((s) => s.scope.kind === kind && s.scope.id === id && s.status === "running");
  const f = filter.toLowerCase();

  const repoMenu = (r: Repo): MenuItem[] => [
    { label: "新建工作树…", onClick: () => setAddingWt(r) },
    { separator: true },
    ...(useStore.getState().settings?.openers ?? []).map((o) => ({ label: `用 ${o.name} 打开`, onClick: () => run(() => api.openPath(r.path, o.id)) })),
    { label: "在文件管理器中打开", onClick: () => run(() => api.openPath(r.path, "explorer")) },
  ];

  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="logo">✦</div>
        <span>Orion Code</span>
      </div>
      <div className="side-search">
        <Icon name="search" size={13} />
        <input placeholder="搜索工作区 / 工作树 / 仓库" value={filter} onChange={(e) => setFilter(e.target.value)} />
      </div>

      <div className="side-section side-ws">
        <div className="side-head">
          <span>工作区</span>
          <button className="icon-btn" title="新建工作区" onClick={() => setDialog("workspace")}><Icon name="plus" size={14} /></button>
        </div>
        {workspaces.filter((w) => w.name.toLowerCase().includes(f)).map((w) => (
          <div
            key={w.id}
            className={`side-item ${selection?.kind === "workspace" && selection.id === w.id ? "active" : ""}`}
            onClick={() => select({ kind: "workspace", id: w.id })}
          >
            <Icon name="workspace" size={15} />
            <div className="side-text">
              <div className="ellipsis">{w.name}</div>
              <div className="side-sub ellipsis">{w.items.map((i) => i.name).join(" · ") || "空"}</div>
            </div>
            {running("workspace", w.id) && <span className="pulse" title="有会话正在运行" />}
          </div>
        ))}
        {workspaces.length === 0 && <div className="side-empty">从一个或多个仓库拉出工作树，组成工作区</div>}
      </div>

      <WorktreeSection filter={f} onAdd={setAddingWt} />

      <div className="side-section grow">
        <div className="side-head">
          <span>仓库</span>
          <button className="icon-btn" title="导入仓库" onClick={() => setDialog("import")}><Icon name="plus" size={14} /></button>
        </div>
        {repos.filter((r) => r.name.toLowerCase().includes(f)).map((r) => (
          <div
            key={r.id}
            className={`side-item ${selection?.kind === "repo" && selection.id === r.id ? "active" : ""}`}
            onClick={() => select({ kind: "repo", id: r.id })}
            onContextMenu={(e) => openMenu(e, repoMenu(r))}
            title={`${r.path}\n右键可新建工作树`}
          >
            <Icon name="repo" size={15} />
            <div className="side-text">
              <div className="ellipsis">{r.name}</div>
            </div>
            {running("repo", r.id) && <span className="pulse" title="有会话正在运行" />}
            <button
              className="icon-btn side-add"
              title="新建工作树"
              onClick={(e) => {
                e.stopPropagation();
                setAddingWt(r);
              }}
            >
              <Icon name="plus" size={13} />
            </button>
          </div>
        ))}
        {repos.length === 0 && <div className="side-empty">通过本地目录或 Git 链接导入仓库</div>}
      </div>

      <div className="side-foot">
        <button className="btn ghost" onClick={() => setDialog("settings")}><Icon name="settings" size={15} /> 设置</button>
      </div>

      {dialog === "import" && <ImportRepoDialog onClose={() => setDialog(null)} />}
      {dialog === "workspace" && <CreateWorkspaceDialog onClose={() => setDialog(null)} />}
      {dialog === "settings" && <SettingsDialog onClose={() => setDialog(null)} />}
      {addingWt && (
        <AddWorktreeDialog
          repoPath={addingWt.path}
          mainPath={useStore.getState().worktrees[addingWt.id]?.[0]?.path ?? addingWt.path}
          onClose={() => setAddingWt(null)}
          onDone={async (p) => {
            await useStore.getState().loadWorktrees(addingWt.id);
            select({ kind: "worktree", id: p });
            useStore.getState().bumpGit();
          }}
        />
      )}
    </aside>
  );
}

/**
 * The 工作树 section: the linked worktrees of every imported repo, grouped by
 * repo. Each one opens as a unit of work of its own (sessions, files, terminal…).
 */
function WorktreeSection({ filter, onAdd }: { filter: string; onAdd: (r: Repo) => void }) {
  const { repos, worktrees, sessions, selection, select, loadWorktrees } = useStore();
  const [collapsed, setCollapsed] = useState(loadCollapsed);

  // Pick up worktrees created or removed outside the app when the window regains focus.
  useEffect(() => {
    const onFocus = () => loadWorktrees();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [loadWorktrees]);

  const toggle = (id: string) => {
    const next = new Set(collapsed);
    next.has(id) ? next.delete(id) : next.add(id);
    setCollapsed(next);
    try {
      localStorage.setItem(COLLAPSED_KEY, JSON.stringify([...next]));
    } catch {
      /* ignore */
    }
  };
  const isRunning = (path: string) => sessions.some((s) => s.status === "running" && s.scope.kind === "worktree" && samePath(s.scope.id, path));

  const groups = repos
    .map((r) => {
      const linked = linkedWorktrees(r, worktrees[r.id]);
      const repoHit = r.name.toLowerCase().includes(filter);
      const shown = filter && !repoHit ? linked.filter((w) => wtMatches(w, filter)) : linked;
      return { repo: r, linked, shown, forced: !!filter && !repoHit };
    })
    .filter((g) => g.shown.length > 0);
  const total = repos.reduce((n, r) => n + linkedWorktrees(r, worktrees[r.id]).length, 0);

  return (
    <div className="side-section side-wt">
      <div className="side-head">
        <span>工作树{total > 0 && <span className="side-count">{total}</span>}</span>
        <button
          className="icon-btn"
          title="新建工作树"
          disabled={repos.length === 0}
          onClick={(e) =>
            repos.length === 1
              ? onAdd(repos[0])
              : openMenu(e, [{ label: "在哪个仓库中新建工作树？", disabled: true }, ...repos.map((r) => ({ label: r.name, onClick: () => onAdd(r) }))])
          }
        >
          <Icon name="plus" size={14} />
        </button>
      </div>
      {groups.map(({ repo: r, linked, shown, forced }) => {
        const open = forced || !collapsed.has(r.id);
        return (
          <div key={r.id}>
            <div
              className="side-group"
              onClick={() => toggle(r.id)}
              onContextMenu={(e) =>
                openMenu(e, [
                  { label: "新建工作树…", onClick: () => onAdd(r) },
                  { label: "打开仓库", onClick: () => select({ kind: "repo", id: r.id }) },
                ])
              }
              title={r.path}
            >
              <span className={`wt-chev ${open ? "open" : ""}`}><Icon name="chevron" size={10} /></span>
              <span className="ellipsis grow">{r.name}</span>
              <span className="muted">{linked.length}</span>
            </div>
            {open &&
              shown.map((w) => (
                <div
                  key={w.path}
                  className={`side-item wt-item ${selection?.kind === "worktree" && samePath(selection.id, w.path) ? "active" : ""} ${w.exists ? "" : "missing"}`}
                  onClick={() => select({ kind: "worktree", id: w.path })}
                  title={`${w.path}\n${w.branch ?? `detached ${w.shortHead ?? ""}`}${w.lockReason ? `\n锁定：${w.lockReason}` : ""}${w.workspace ? `\n工作区：${w.workspace.name}` : ""}`}
                >
                  <Icon name="branch" size={14} />
                  <div className="side-text">
                    <div className="ellipsis">{w.branch ?? `@${w.shortHead ?? ""}`}</div>
                    <div className="side-sub ellipsis">{baseName(w.path)}</div>
                  </div>
                  {w.locked && <span className="badge warn">锁定</span>}
                  {!w.exists && <span className="badge warn">失效</span>}
                  {w.workspace && <span className="wt-mark" title={`属于工作区「${w.workspace.name}」`}>WS</span>}
                  {isRunning(w.path) && <span className="pulse" title="有会话正在运行" />}
                </div>
              ))}
          </div>
        );
      })}
      {total === 0 && <div className="side-empty">在仓库上新建工作树，每个工作树都有独立的 AI 会话、文件与终端</div>}
    </div>
  );
}

function wtMatches(w: WorktreeEntry, f: string) {
  return baseName(w.path).toLowerCase().includes(f) || (w.branch ?? "").toLowerCase().includes(f);
}
