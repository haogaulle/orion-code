import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { findWorktree, run, scopeKey, useStore } from "../lib/store";
import { paneCount, useTerms } from "../lib/terminal";
import { dirtyCount, useFiles, workspaceMounts, wsRoot } from "../lib/files";
import type { Repo, Workspace, WorkspaceItem, WorktreeEntry } from "../lib/types";
import { effectiveWorkDir, effectiveWorkDirs, primaryWorkDir, samePath } from "../lib/util";
import { MenuItem, openMenu } from "../components/ContextMenu";
import { CreateWorkspaceDialog } from "../components/CreateWorkspaceDialog";
import { confirmDialog, promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { OpenWith } from "../components/OpenWith";
import { RunButton, type RunTarget } from "../components/RunConfigs";
import { WorkDirDialog } from "../components/WorktreeDialogs";
import { BranchesView } from "./BranchesView";
import { ChangesView } from "./ChangesView";
import { FilesView } from "./FilesView";
import { useOverview } from "./RepoView";
import { ScopeLayout } from "./ScopeLayout";
import { SessionsView } from "./SessionsView";
import { TerminalPanel } from "./TerminalPanel";


/** One member of the workspace in the switcher bar: branch, change count, and actions on right-click. */
function TreeTab({
  ws,
  item,
  on,
  onClick,
  onTerminal,
  onEditWorkDir,
}: {
  ws: Workspace;
  item: WorkspaceItem;
  on: boolean;
  onClick: () => void;
  onTerminal: () => void;
  onEditWorkDir: (repo: Repo, wt: WorktreeEntry) => void;
}) {
  const o = useOverview(item.path);
  const repo = useStore((s) => s.repos.find((r) => r.id === item.repoId));
  const worktrees = useStore((s) => s.worktrees);
  const openers = useStore((s) => s.settings?.openers ?? []);
  const refresh = useStore((s) => s.refresh);
  const select = useStore((s) => s.select);
  const dirs = item.workDirs ?? [];
  const primary = primaryWorkDir(item.path, dirs);
  const allEff = effectiveWorkDirs(item.path, dirs);
  const isLinkedWorktree = !!repo && !samePath(item.path, repo.path);
  const wtEntry = isLinkedWorktree ? findWorktree(worktrees, item.path)?.entry : undefined;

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
    ...openers.map((op) => ({
      label: `用 ${op.name} 打开`,
      onClick: () => run(() => api.openPath(primary, op.id, undefined, dirs.length >= 2 ? item.path : undefined)),
    })),
    { label: "在文件管理器中打开", onClick: () => run(() => api.openPath(primary, "explorer")) },
    { label: "在终端中打开", onClick: onTerminal },
    ...(dirs.length > 1
      ? [
          { label: "复制全部工作目录路径", onClick: () => navigator.clipboard.writeText(allEff.join("\n")) },
          { label: "复制工作树根路径", onClick: () => navigator.clipboard.writeText(item.path) },
        ]
      : dirs.length === 1
        ? [
            { label: "复制工作目录路径", onClick: () => navigator.clipboard.writeText(primary) },
            { label: "复制工作树根路径", onClick: () => navigator.clipboard.writeText(item.path) },
          ]
        : [{ label: "复制路径", onClick: () => navigator.clipboard.writeText(item.path) }]),
    ...(isLinkedWorktree && repo && wtEntry
      ? [{ label: dirs.length > 0 ? "修改工作树工作目录…" : "设置工作树工作目录…", disabled: !wtEntry.exists, onClick: () => onEditWorkDir(repo, wtEntry) }]
      : []),
    { label: "打开源仓库", disabled: !repo, onClick: () => repo && select({ kind: "repo", id: repo.id }) },
    { label: "作为独立工作单元打开", disabled: !repo || !isLinkedWorktree || (o ? !o.exists : false), onClick: () => select({ kind: "worktree", id: item.path }) },
    { separator: true },
    { label: "从工作区移除…", danger: true, onClick: remove },
  ];
  const dirDesc = dirs.length
    ? `\n工作目录：\n${dirs.map((d, idx) => `  ${dirs.length > 1 && idx === 0 ? "[主] " : ""}${d}: ${effectiveWorkDir(item.path, d)}`).join("\n")}\n工作树根目录：${item.path}`
    : "";
  return (
    <button
      className={on ? "on" : ""}
      title={`${primary}${dirDesc}${o?.lastSubject ? `\n最近提交：${o.lastSubject}` : ""}\n右键查看更多操作`}
      onClick={onClick}
      onContextMenu={(e) => openMenu(e, menu)}
    >
      <Icon name="repo" size={13} /> {item.name}
      <span className="muted">{o?.branch ?? item.branch}</span>
      {dirs.length > 1 && <span className="badge" title={`包含 ${dirs.length} 个工作目录`}>{dirs.length} 目录</span>}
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
  const [editingWorkDir, setEditingWorkDir] = useState<{ repo: Repo; wt: WorktreeEntry } | null>(null);
  const refresh = useStore((s) => s.refresh);
  const loadWorktrees = useStore((s) => s.loadWorktrees);
  const select = useStore((s) => s.select);
  const sessions = useStore((s) => s.sessions.filter((x) => x.scope.kind === "workspace" && x.scope.id === ws.id).length);
  const termKey = scopeKey({ kind: "workspace", id: ws.id });
  const terms = useTerms((s) => paneCount(s.scopes[termKey]));
  const unsaved = useFiles((s) => dirtyCount(s.scopes[termKey]));
  const repos = useStore((s) => s.repos);
  const mounts = workspaceMounts(ws);
  // Each repository's run configurations run relative to its worktree root inside the workspace.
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
          {ws.items.map((i) => {
            const dirs = i.workDirs ?? [];
            const title = dirs.length
              ? `工作目录：\n${dirs.map((d) => `  - ${d}: ${effectiveWorkDir(i.path, d)}`).join("\n")}\n工作树根目录：${i.path}`
              : i.path;
            return (
              <span key={i.path} className="pill" title={title}>
                <Icon name="branch" size={12} /> {i.name}:{i.branch}
                {dirs.length > 1 && <span className="badge">{dirs.length} 目录</span>}
              </span>
            );
          })}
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
                      <TreeTab
                        key={i.path}
                        ws={ws}
                        item={i}
                        on={treePath === i.path}
                        onClick={() => setTreePath(i.path)}
                        onTerminal={() => openTerminal(primaryWorkDir(i.path, i.workDirs), i.name)}
                        onEditWorkDir={(repo, wt) => setEditingWorkDir({ repo, wt })}
                      />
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
                  repoDirs={Object.fromEntries(mounts.map((m) => [m.name, m.rel ? `${m.item.branch} · ${m.rel}` : m.item.branch]))}
                  onTerminal={openTerminal}
                />
              )}
              {tab === "changes" && <ChangesView scope={{ kind: "workspace", id: ws.id }} />}
              {tab === "terminal" && (
                <TerminalPanel
                  scope={termKey}
                  places={[{ path: ws.path, label: ws.name }, ...mounts.map((m) => ({ path: m.path, label: m.name }))]}
                  runs={runs}
                />
              )}
            </>
          );
        }}
      />
      {addDialog && <CreateWorkspaceDialog workspace={ws} onClose={() => setAddDialog(false)} />}
      {editingWorkDir && (
        <WorkDirDialog
          wt={editingWorkDir.wt}
          onClose={() => setEditingWorkDir(null)}
          onSubmit={async (workDirs) => {
            const r = await api.worktreeAction(editingWorkDir.repo.path, { op: "setWorkDirs", path: editingWorkDir.wt.path, workDirs });
            useStore.getState().toast(r.message, "success");
            await Promise.all([refresh(), loadWorktrees(editingWorkDir.repo.id)]);
            useStore.getState().bumpGit();
            return true;
          }}
        />
      )}
    </div>
  );
}
