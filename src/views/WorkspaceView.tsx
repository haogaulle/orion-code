import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { run, scopeKey, useStore } from "../lib/store";
import { paneCount, useTerms } from "../lib/terminal";
import { dirtyCount, useFiles } from "../lib/files";
import type { Workspace, WorkspaceItem } from "../lib/types";
import { MenuItem, openMenu } from "../components/ContextMenu";
import { CreateWorkspaceDialog } from "../components/CreateWorkspaceDialog";
import { confirmDialog, promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { relTo } from "../lib/util";
import { OpenWith } from "../components/OpenWith";
import { RunButton, type RunTarget } from "../components/RunConfigs";
import { BranchesView } from "./BranchesView";
import { ChangesView } from "./ChangesView";
import { FilesView } from "./FilesView";
import { useOverview } from "./RepoView";
import { ScopeLayout } from "./ScopeLayout";
import { SessionsView } from "./SessionsView";
import { TerminalPanel } from "./TerminalPanel";


/** One repo of the workspace in the switcher bar: branch, change count, and actions on right-click. */
function TreeTab({ ws, item, on, onClick, onTerminal }: { ws: Workspace; item: WorkspaceItem; on: boolean; onClick: () => void; onTerminal: () => void }) {
  const o = useOverview(item.path);
  const repo = useStore((s) => s.repos.find((r) => r.id === item.repoId));
  const openers = useStore((s) => s.settings?.openers ?? []);
  const { refresh, select } = useStore();
  const remove = async () => {
    const r = await confirmDialog({
      title: "从工作区移除",
      message: `移除工作树「${item.name}」？未提交的改动将丢失。`,
      danger: true,
      okText: "移除",
      checkbox: item.createdBranch ? `同时删除分支 ${item.branch}` : undefined,
    });
    if (!r.ok) return;
    if ((await run(() => api.workspaceRemoveItem(ws.id, item.path, r.checked), "已移除")) !== undefined) {
      await refresh();
      useStore.getState().bumpGit();
    }
  };
  const menu: MenuItem[] = [
    ...openers.map((op) => ({ label: `用 ${op.name} 打开`, onClick: () => run(() => api.openPath(item.path, op.id)) })),
    { label: "在文件管理器中打开", onClick: () => run(() => api.openPath(item.path, "explorer")) },
    { label: "在终端中打开", onClick: onTerminal },
    { label: "打开源仓库", disabled: !repo, onClick: () => repo && select({ kind: "repo", id: repo.id }) },
    { label: "作为独立工作单元打开", disabled: !repo || (o ? !o.exists : false), onClick: () => select({ kind: "worktree", id: item.path }) },
    { separator: true },
    { label: "从工作区移除…", danger: true, onClick: remove },
  ];
  return (
    <button
      className={on ? "on" : ""}
      title={`${item.path}${o?.lastSubject ? `\n最近提交：${o.lastSubject}` : ""}\n右键查看更多操作`}
      onClick={onClick}
      onContextMenu={(e) => openMenu(e, menu)}
    >
      <Icon name="repo" size={13} /> {item.name}
      <span className="muted">{o?.branch ?? item.branch}</span>
      {o && o.changes > 0 && <span className="badge warn">{o.changes}</span>}
      {o && o.ahead > 0 && <span className="badge">↑{o.ahead}</span>}
      {o && o.behind > 0 && <span className="badge">↓{o.behind}</span>}
      {o && !o.exists && <span className="badge warn">目录不存在</span>}
    </button>
  );
}

export function WorkspaceView({ ws }: { ws: Workspace }) {
  const [treePath, setTreePath] = useState(ws.items[0]?.path ?? "");
  const [addDialog, setAddDialog] = useState(false);
  const { refresh, select } = useStore();
  const sessions = useStore((s) => s.sessions.filter((x) => x.scope.kind === "workspace" && x.scope.id === ws.id).length);
  const termKey = scopeKey({ kind: "workspace", id: ws.id });
  const terms = useTerms((s) => paneCount(s.scopes[termKey]));
  const unsaved = useFiles((s) => dirtyCount(s.scopes[termKey]));
  const repos = useStore((s) => s.repos);
  // Each repository's run configurations run in its worktree inside the workspace.
  const runs: RunTarget[] = ws.items.flatMap((i) => {
    const repo = repos.find((r) => r.id === i.repoId);
    return repo ? [{ repo, base: i.path, label: i.name }] : [];
  });
  useEffect(() => {
    if (!ws.items.some((i) => i.path === treePath)) setTreePath(ws.items[0]?.path ?? "");
  }, [ws, treePath]);

  const del = async () => {
    const r = await confirmDialog({
      title: "删除工作区",
      message: `删除工作区「${ws.name}」？\n将移除其中所有 git worktree 并删除目录 ${ws.path}，未提交的改动会丢失。`,
      danger: true,
      okText: "删除",
      checkbox: "同时删除为该工作区新建的分支",
    });
    if (!r.ok) return;
    if ((await run(() => api.workspaceDelete(ws.id, r.checked), "工作区已删除")) !== undefined) {
      await refresh();
      select(null);
    }
  };

  const rename = async () => {
    const n = await promptDialog({ title: "重命名工作区", initial: ws.name });
    if (n && (await run(() => api.workspaceRename(ws.id, n))) !== undefined) refresh();
  };

  return (
    <div className="view">
      <header className="view-head">
        <div className="view-title">
          <Icon name="workspace" size={18} />
          <h2>{ws.name}</h2>
          {ws.items.map((i) => (
            <span key={i.path} className="pill" title={i.path}><Icon name="branch" size={12} /> {i.name}:{i.branch}</span>
          ))}
        </div>
        <div className="view-sub mono ellipsis" title={ws.path}>{ws.path}</div>
        <div className="view-actions">
          <RunButton termKey={termKey} targets={runs} />
          <OpenWith path={ws.path} workspaceId={ws.id} />
          <button className="btn sm" onClick={() => setAddDialog(true)}><Icon name="plus" size={14} /> 添加仓库</button>
          <button className="icon-btn" onClick={(e) => openMenu(e, [
            { label: "重命名", onClick: rename },
            { separator: true },
            { label: "删除工作区", danger: true, onClick: del },
          ])}><Icon name="more" size={16} /></button>
        </div>
      </header>
      <ScopeLayout
        id={`ws.${ws.id}`}
        termKey={termKey}
        counts={{ sessions, files: unsaved, history: ws.items.length, terminal: terms }}
        render={(tab, show) => {
          const openTerminal = (path: string, label: string) => {
            useTerms.getState().newTab(termKey, path, label);
            show("terminal");
          };
          return (
            <>
              {tab === "sessions" && <SessionsView scope={{ kind: "workspace", id: ws.id }} />}
              {tab === "history" && (
                <div className="col fill">
                  <div className="tree-switch">
                    {ws.items.map((i) => (
                      <TreeTab key={i.path} ws={ws} item={i} on={treePath === i.path} onClick={() => setTreePath(i.path)} onTerminal={() => openTerminal(i.path, i.name)} />
                    ))}
                    <button title="向工作区添加仓库" onClick={() => setAddDialog(true)}><Icon name="plus" size={13} /> 添加仓库</button>
                  </div>
                  {treePath ? <BranchesView key={treePath} path={treePath} /> : <div className="empty">工作区中还没有仓库</div>}
                </div>
              )}
              {tab === "files" && (
                <FilesView
                  scope={{ kind: "workspace", id: ws.id }}
                  root={ws.path}
                  rootName={ws.name}
                  repoDirs={Object.fromEntries(ws.items.flatMap((i) => { const r = relTo(ws.path, i.path); return r && !r.includes("/") ? [[r, i.branch]] : []; }))}
                  onTerminal={openTerminal}
                />
              )}
              {tab === "changes" && <ChangesView scope={{ kind: "workspace", id: ws.id }} />}
              {tab === "terminal" && (
                <TerminalPanel
                  scope={termKey}
                  places={[{ path: ws.path, label: ws.name }, ...ws.items.map((i) => ({ path: i.path, label: i.name }))]}
                  runs={runs}
                />
              )}
            </>
          );
        }}
      />
      {addDialog && <CreateWorkspaceDialog workspace={ws} onClose={() => setAddDialog(false)} />}
    </div>
  );
}
