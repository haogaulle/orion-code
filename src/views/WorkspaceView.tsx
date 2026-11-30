import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { Workspace, WorkspaceItem } from "../lib/types";
import { openMenu } from "../components/ContextMenu";
import { CreateWorkspaceDialog } from "../components/CreateWorkspaceDialog";
import { confirmDialog, promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { OpenWith } from "../components/OpenWith";
import { BranchesView } from "./BranchesView";
import { ChangesView } from "./ChangesView";
import { TabBar, useOverview } from "./RepoView";
import { SessionsView } from "./SessionsView";

type Tab = "sessions" | "trees" | "history" | "changes";

function TreeCard({ ws, item, onHistory }: { ws: Workspace; item: WorkspaceItem; onHistory: () => void }) {
  const o = useOverview(item.path);
  const repo = useStore((s) => s.repos.find((r) => r.id === item.repoId));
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
    if ((await run(() => api.workspaceRemoveItem(ws.id, item.path, r.checked), "已移除")) !== undefined) refresh();
  };
  return (
    <div className="tree-card">
      <div className="tree-card-head">
        <Icon name="repo" size={15} />
        <b>{item.name}</b>
        <span className="pill"><Icon name="branch" size={12} /> {o?.branch ?? item.branch}</span>
        {o && o.changes > 0 && <span className="pill warn">{o.changes} 处改动</span>}
        {o && (o.ahead > 0 || o.behind > 0) && <span className="pill">↑{o.ahead} ↓{o.behind}</span>}
        {o && !o.exists && <span className="pill danger">目录不存在</span>}
        <div className="grow" />
        <button className="icon-btn" onClick={(e) => openMenu(e, [
          { label: "查看分支与历史", onClick: onHistory },
          { label: "打开源仓库", disabled: !repo, onClick: () => repo && select({ kind: "repo", id: repo.id }) },
          { separator: true },
          { label: "从工作区移除", danger: true, onClick: remove },
        ])}><Icon name="more" size={15} /></button>
      </div>
      <div className="muted mono small ellipsis">{item.path}</div>
      {o?.lastSubject && <div className="small ellipsis">最近提交：{o.lastSubject}</div>}
      <div className="row gap">
        <OpenWith path={item.path} compact />
        <button className="btn sm" onClick={onHistory}><Icon name="history" size={13} /> 历史</button>
      </div>
    </div>
  );
}

export function WorkspaceView({ ws }: { ws: Workspace }) {
  const [tab, setTab] = useState<Tab>(() => (localStorage.getItem(`tab.ws.${ws.id}`) as Tab) || "sessions");
  const [treePath, setTreePath] = useState(ws.items[0]?.path ?? "");
  const [addDialog, setAddDialog] = useState(false);
  const { refresh, select } = useStore();
  const sessions = useStore((s) => s.sessions.filter((x) => x.scope.kind === "workspace" && x.scope.id === ws.id).length);

  useEffect(() => {
    try {
      localStorage.setItem(`tab.ws.${ws.id}`, tab);
    } catch {
      /* ignore */
    }
  }, [tab, ws.id]);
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
          <OpenWith path={ws.path} workspaceId={ws.id} />
          <button className="btn sm" onClick={() => setAddDialog(true)}><Icon name="plus" size={14} /> 添加仓库</button>
          <button className="icon-btn" onClick={(e) => openMenu(e, [
            { label: "重命名", onClick: rename },
            { separator: true },
            { label: "删除工作区", danger: true, onClick: del },
          ])}><Icon name="more" size={16} /></button>
        </div>
      </header>
      <TabBar
        tab={tab}
        setTab={setTab}
        tabs={[["sessions", "AI 会话", "chat", sessions], ["trees", "工作树", "repo", ws.items.length], ["history", "分支与历史", "history"], ["changes", "改动", "file"]]}
      />
      <div className="view-body">
        {tab === "sessions" && <SessionsView scope={{ kind: "workspace", id: ws.id }} />}
        {tab === "trees" && (
          <div className="trees">
            {ws.items.map((i) => <TreeCard key={i.path} ws={ws} item={i} onHistory={() => { setTreePath(i.path); setTab("history"); }} />)}
            {ws.items.length === 0 && <div className="empty">工作区中还没有仓库</div>}
          </div>
        )}
        {tab === "history" && (
          <div className="col fill">
            {ws.items.length > 1 && (
              <div className="tree-switch">
                {ws.items.map((i) => (
                  <button key={i.path} className={treePath === i.path ? "on" : ""} onClick={() => setTreePath(i.path)}>
                    <Icon name="repo" size={13} /> {i.name}
                  </button>
                ))}
              </div>
            )}
            {treePath ? <BranchesView key={treePath} path={treePath} /> : <div className="empty">没有工作树</div>}
          </div>
        )}
        {tab === "changes" && <ChangesView scope={{ kind: "workspace", id: ws.id }} />}
      </div>
      {addDialog && <CreateWorkspaceDialog workspace={ws} onClose={() => setAddDialog(false)} />}
    </div>
  );
}
