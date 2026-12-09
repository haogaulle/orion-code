import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { run, scopeKey, useStore } from "../lib/store";
import { paneCount, useTerms } from "../lib/terminal";
import { dirtyCount, useFiles, wsRoot } from "../lib/files";
import type { Workspace, WorkspaceItem } from "../lib/types";
import { MenuItem, openMenu } from "../components/ContextMenu";
import { CreateWorkspaceDialog } from "../components/CreateWorkspaceDialog";
import { confirmDialog, promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { OpenWith } from "../components/OpenWith";
import { RunButton, type RunTarget } from "../components/RunConfigs";
import { BranchesView } from "./BranchesView";
import { ChangesView } from "./ChangesView";
import { FilesView } from "./FilesView";
import { useOverview } from "./RepoView";
import { ScopeLayout } from "./ScopeLayout";
import { SessionsView } from "./SessionsView";
import { TerminalPanel } from "./TerminalPanel";


/** One member of the workspace in the switcher bar: branch, change count, and actions on right-click. */
function TreeTab({ ws, item, on, onClick, onTerminal }: { ws: Workspace; item: WorkspaceItem; on: boolean; onClick: () => void; onTerminal: () => void }) {
  const o = useOverview(item.path);
  const repo = useStore((s) => s.repos.find((r) => r.id === item.repoId));
  const openers = useStore((s) => s.settings?.openers ?? []);
  const refresh = useStore((s) => s.refresh);
  const select = useStore((s) => s.select);
  const remove = async () => {
    const own = !!item.createdWorktree;
    const r = await confirmDialog({
      title: "从工作区移除",
      message: `从工作区移除「${item.name}」？\n${item.path}\n\n它会留在原位置，可以随时再加入。${own ? "\n它是为这个工作区创建的工作树，也可以一并删除（未提交的改动会丢失）。" : ""}`,
      okText: "移除",
      checkboxes: [own && "同时删除这个工作树", own && item.createdBranch && `同时删除分支 ${item.branch}（仅在删除工作树时）`],
    });
    if (!r.ok) return;
    const delWt = own && r.checks[0];
    if ((await run(() => api.workspaceRemoveItem(ws.id, item.path, delWt, delWt && !!r.checks[1]), delWt ? "已移除并删除工作树" : "已从工作区移除")) !== undefined) {
      if (delWt) await useStore.getState().loadWorktrees();
      await refresh();
      useStore.getState().bumpGit();
    }
  };
  const menu: MenuItem[] = [
    ...openers.map((op) => ({ label: `用 ${op.name} 打开`, onClick: () => run(() => api.openPath(item.path, op.id)) })),
    { label: "在文件管理器中打开", onClick: () => run(() => api.openPath(item.path, "explorer")) },
    { label: "在终端中打开", onClick: onTerminal },
    { label: "复制路径", onClick: () => navigator.clipboard.writeText(item.path) },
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
  const refresh = useStore((s) => s.refresh);
  const select = useStore((s) => s.select);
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
    const own = ws.items.filter((i) => i.createdWorktree);
    const r = await confirmDialog({
      title: "删除工作区",
      message: `删除工作区「${ws.name}」？\n工作区的 AI 会话会一并删除；其中的仓库和工作树都留在原位置。${own.length ? `\n\n为该工作区创建的工作树：\n${own.map((i) => i.path).join("\n")}` : ""}`,
      danger: true,
      okText: "删除",
      checkbox: own.length ? "同时删除为该工作区创建的工作树及分支（未提交的改动会丢失；仍被其他工作区使用的除外）" : undefined,
    });
    if (!r.ok) return;
    if ((await run(() => api.workspaceDelete(ws.id, own.length > 0 && r.checked), "工作区已删除")) !== undefined) {
      await refresh();
      await useStore.getState().loadWorktrees();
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
        <div className="view-sub mono ellipsis" title={`工作区目录（由应用自动管理）：${ws.path}\n只存放 AGENTS.md / CLAUDE.md / .code-workspace；AI 会话在这里运行，并可访问所有成员（成员都留在原位置）`}>{ws.path}</div>
        <div className="view-actions">
          <RunButton termKey={termKey} targets={runs} />
          <OpenWith path={ws.path} workspaceId={ws.id} />
          <button className="btn sm" onClick={() => setAddDialog(true)}><Icon name="plus" size={14} /> 添加仓库或工作树</button>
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
                    <button title="向工作区添加仓库或工作树（原地引用，不移动）" onClick={() => setAddDialog(true)}><Icon name="plus" size={13} /> 添加</button>
                  </div>
                  {treePath ? <BranchesView key={treePath} path={treePath} /> : <div className="empty">工作区中还没有仓库或工作树</div>}
                </div>
              )}
              {tab === "files" && (
                <FilesView
                  scope={{ kind: "workspace", id: ws.id }}
                  root={wsRoot(ws.id)}
                  rootName={ws.name}
                  repoDirs={Object.fromEntries(ws.items.map((i) => [i.name, i.branch]))}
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
