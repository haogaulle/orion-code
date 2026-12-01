import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { run, useStore, type Layout } from "../lib/store";
import type { Repo, WorktreeEntry } from "../lib/types";
import { baseName, samePath } from "../lib/util";
import { openMenu } from "./ContextMenu";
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

export function Sidebar() {
  const { repos, workspaces, sessions, selection, select, layout, setLayout } = useStore();
  const [dialog, setDialog] = useState<"import" | "workspace" | "settings" | null>(null);
  const [filter, setFilter] = useState("");

  const running = (kind: "repo" | "workspace", id: string) =>
    sessions.some((s) => s.scope.kind === kind && s.scope.id === id && s.status === "running");
  const f = filter.toLowerCase();

  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="logo">✦</div>
        <span>Orion Code</span>
      </div>
      <div className="side-mode">
        <div className="seg-tabs sm" title="按工作区组织，或直接按仓库的工作树组织">
          {([["workspace", "工作区"], ["worktree", "工作树"]] as [Layout, string][]).map(([id, label]) => (
            <button key={id} className={layout === id ? "on" : ""} onClick={() => setLayout(id)}>{label}</button>
          ))}
        </div>
      </div>
      <div className="side-search">
        <Icon name="search" size={13} />
        <input placeholder={layout === "worktree" ? "搜索仓库 / 工作树 / 分支" : "搜索仓库 / 工作区"} value={filter} onChange={(e) => setFilter(e.target.value)} />
      </div>

      {layout === "worktree" ? (
        <WorktreeTree filter={f} onImport={() => setDialog("import")} />
      ) : (
        <>
          <div className="side-section">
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
                title={r.path}
              >
                <Icon name="repo" size={15} />
                <div className="side-text">
                  <div className="ellipsis">{r.name}</div>
                </div>
                {running("repo", r.id) && <span className="pulse" title="有会话正在运行" />}
              </div>
            ))}
            {repos.length === 0 && <div className="side-empty">通过本地目录或 Git 链接导入仓库</div>}
          </div>
        </>
      )}

      <div className="side-foot">
        <button className="btn ghost" onClick={() => setDialog("settings")}><Icon name="settings" size={15} /> 设置</button>
      </div>

      {dialog === "import" && <ImportRepoDialog onClose={() => setDialog(null)} />}
      {dialog === "workspace" && <CreateWorkspaceDialog onClose={() => setDialog(null)} />}
      {dialog === "settings" && <SettingsDialog onClose={() => setDialog(null)} />}
    </aside>
  );
}

/** Worktree layout: every imported repo with its linked worktrees beneath it. */
function WorktreeTree({ filter, onImport }: { filter: string; onImport: () => void }) {
  const { repos, worktrees, sessions, selection, select, loadWorktrees } = useStore();
  const [collapsed, setCollapsed] = useState(loadCollapsed);
  const [adding, setAdding] = useState<Repo | null>(null);
  const [reloading, setReloading] = useState(false);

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
  const runningAt = (pred: (kind: string, id: string) => boolean) => sessions.some((s) => s.status === "running" && pred(s.scope.kind, s.scope.id));

  const reload = async () => {
    setReloading(true);
    await loadWorktrees();
    setReloading(false);
  };

  return (
    <div className="side-section grow">
      <div className="side-head">
        <span>仓库与工作树</span>
        <span className="row" style={{ gap: 2 }}>
          <button className="icon-btn" title="刷新工作树列表" disabled={reloading} onClick={reload}><Icon name="refresh" size={13} /></button>
          <button className="icon-btn" title="导入仓库" onClick={onImport}><Icon name="plus" size={14} /></button>
        </span>
      </div>
      {repos.map((r) => {
        const list = worktrees[r.id];
        // Linked worktrees: everything except the directory the repo was imported from (that is the repo row itself).
        const linked = (list ?? []).filter((w) => !w.isRepoRoot && !samePath(w.path, r.path));
        const repoHit = r.name.toLowerCase().includes(filter);
        const shown = filter && !repoHit ? linked.filter((w) => wtMatches(w, filter)) : linked;
        if (filter && !repoHit && shown.length === 0) return null;
        const open = !collapsed.has(r.id) || (!!filter && !repoHit);
        const head = list?.find((w) => w.isRepoRoot);
        return (
          <div key={r.id} className="wt-group">
            <div
              className={`side-item ${selection?.kind === "repo" && selection.id === r.id ? "active" : ""}`}
              onClick={() => select({ kind: "repo", id: r.id })}
              onContextMenu={(e) =>
                openMenu(e, [
                  { label: "新建工作树…", onClick: () => setAdding(r) },
                  { label: open ? "折叠" : "展开", disabled: linked.length === 0, onClick: () => toggle(r.id) },
                  { separator: true },
                  ...(useStore.getState().settings?.openers ?? []).map((o) => ({ label: `用 ${o.name} 打开`, onClick: () => run(() => api.openPath(r.path, o.id)) })),
                  { label: "在文件管理器中打开", onClick: () => run(() => api.openPath(r.path, "explorer")) },
                ])
              }
              title={`${r.path}\n右键可新建工作树`}
            >
              <span
                className={`wt-chev ${open ? "open" : ""} ${linked.length ? "" : "none"}`}
                onClick={(e) => {
                  e.stopPropagation();
                  if (linked.length) toggle(r.id);
                }}
              >
                <Icon name="chevron" size={11} />
              </span>
              <Icon name="repo" size={15} />
              <div className="side-text">
                <div className="ellipsis">{r.name}</div>
                {head && <div className="side-sub ellipsis">{head.branch ?? `@${head.shortHead ?? ""}`}{linked.length ? ` · ${linked.length} 个工作树` : ""}</div>}
              </div>
              {runningAt((k, id) => k === "repo" && id === r.id) && <span className="pulse" title="有会话正在运行" />}
              <button
                className="icon-btn side-add"
                title="新建工作树"
                onClick={(e) => {
                  e.stopPropagation();
                  setAdding(r);
                }}
              >
                <Icon name="plus" size={13} />
              </button>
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
                  {runningAt((k, id) => k === "worktree" && samePath(id, w.path)) && <span className="pulse" title="有会话正在运行" />}
                </div>
              ))}
            {open && list && linked.length === 0 && !filter && <div className="side-empty wt-empty">没有其他工作树</div>}
          </div>
        );
      })}
      {repos.length === 0 && <div className="side-empty">导入仓库后，在这里直接按工作树组织工作：每个工作树都有独立的 AI 会话、文件与终端</div>}
      {adding && (
        <AddWorktreeDialog
          repoPath={adding.path}
          mainPath={worktrees[adding.id]?.[0]?.path ?? adding.path}
          onClose={() => setAdding(null)}
          onDone={async (p) => {
            await loadWorktrees(adding.id);
            select({ kind: "worktree", id: p });
            useStore.getState().bumpGit();
          }}
        />
      )}
    </div>
  );
}

function wtMatches(w: WorktreeEntry, f: string) {
  return baseName(w.path).toLowerCase().includes(f) || (w.branch ?? "").toLowerCase().includes(f);
}
