import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { Repo, RepoOverview } from "../lib/types";
import { openMenu } from "../components/ContextMenu";
import { CreateWorkspaceDialog } from "../components/CreateWorkspaceDialog";
import { confirmOk } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { OpenWith } from "../components/OpenWith";
import { BranchesView } from "./BranchesView";
import { ChangesView } from "./ChangesView";
import { SessionsView } from "./SessionsView";
import { WorktreesView } from "./WorktreesView";
import { baseName } from "../lib/util";

export type Tab = "sessions" | "trees" | "history" | "changes";

export function TabBar({ tab, setTab, tabs }: { tab: string; setTab: (t: any) => void; tabs: [string, string, string, number?][] }) {
  return (
    <div className="tabbar">
      {tabs.map(([id, label, icon, count]) => (
        <button key={id} className={tab === id ? "on" : ""} onClick={() => setTab(id)}>
          <Icon name={icon} size={14} /> {label}
          {!!count && <span className="count">{count}</span>}
        </button>
      ))}
    </div>
  );
}

export function useOverview(path: string) {
  const gitTick = useStore((s) => s.gitTick);
  const [o, setO] = useState<RepoOverview | null>(null);
  useEffect(() => {
    if (!path) return setO(null);
    let live = true;
    api.repoOverview(path).then((r) => live && setO(r)).catch(() => live && setO(null));
    return () => {
      live = false;
    };
  }, [path, gitTick]);
  return o;
}

export function RepoView({ repo }: { repo: Repo }) {
  const [tab, setTab] = useState<Tab>(() => (localStorage.getItem(`tab.repo.${repo.id}`) as Tab) || "sessions");
  const [wsDialog, setWsDialog] = useState(false);
  const [treePath, setTreePath] = useState(repo.path);
  const o = useOverview(repo.path);
  const trees = (o?.worktrees ?? []).filter((w) => !w.prunable && !w.bare);
  const { refresh, select } = useStore();
  const sessions = useStore((s) => s.sessions.filter((x) => x.scope.kind === "repo" && x.scope.id === repo.id).length);

  useEffect(() => {
    try {
      localStorage.setItem(`tab.repo.${repo.id}`, tab);
    } catch {
      /* ignore */
    }
  }, [tab, repo.id]);
  useEffect(() => {
    if (o && treePath !== repo.path && !trees.some((w) => w.path === treePath)) setTreePath(repo.path);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [o, treePath, repo.path]);

  const remove = async () => {
    if (!(await confirmOk({ title: "移除仓库", message: `从 Orion Code 中移除「${repo.name}」？\n不会删除磁盘上的文件，但会删除该仓库下的会话记录。`, danger: true, okText: "移除" }))) return;
    if ((await run(() => api.repoRemove(repo.id), "已移除")) !== undefined) {
      await refresh();
      select(null);
    }
  };

  return (
    <div className="view">
      <header className="view-head">
        <div className="view-title">
          <Icon name="repo" size={18} />
          <h2>{repo.name}</h2>
          {o?.branch !== undefined && (
            <span className="pill" title="当前分支">
              <Icon name="branch" size={12} /> {o.branch ?? `detached ${o.head ?? ""}`}
              {o.ahead > 0 && <span className="badge">↑{o.ahead}</span>}
              {o.behind > 0 && <span className="badge">↓{o.behind}</span>}
            </span>
          )}
          {o && o.changes > 0 && <span className="pill warn">{o.changes} 处改动</span>}
          {o && !o.exists && <span className="pill danger">目录不存在</span>}
        </div>
        <div className="view-sub mono ellipsis" title={repo.path}>{repo.path}{repo.originUrl ? `  ·  ${repo.originUrl}` : ""}</div>
        <div className="view-actions">
          <OpenWith path={repo.path} />
          <button className="btn sm" onClick={() => setWsDialog(true)}><Icon name="workspace" size={14} /> 创建工作区</button>
          <button className="icon-btn" onClick={(e) => openMenu(e, [{ label: "移除仓库", danger: true, onClick: remove }])}><Icon name="more" size={16} /></button>
        </div>
      </header>
      <TabBar tab={tab} setTab={setTab} tabs={[["sessions", "AI 会话", "chat", sessions], ["trees", "工作树", "branch", o?.worktrees.length], ["history", "分支与历史", "history"], ["changes", "改动", "file", o?.changes]]} />
      <div className="view-body">
        {tab === "sessions" && <SessionsView scope={{ kind: "repo", id: repo.id }} />}
        {tab === "trees" && <WorktreesView repo={repo} onHistory={(p) => { setTreePath(p); setTab("history"); }} />}
        {tab === "history" && (
          <div className="col fill">
            {trees.length > 1 && (
              <div className="tree-switch" title="切换要查看的工作树">
                {trees.map((w) => (
                  <button key={w.path} className={treePath === w.path ? "on" : ""} title={w.path} onClick={() => setTreePath(w.path)}>
                    <Icon name={w.path === repo.path ? "repo" : "branch"} size={13} /> {w.path === repo.path ? repo.name : baseName(w.path)}
                    <span className="muted">{w.branch ?? "detached"}</span>
                  </button>
                ))}
              </div>
            )}
            <BranchesView key={treePath} path={treePath} />
          </div>
        )}
        {tab === "changes" && <ChangesView scope={{ kind: "repo", id: repo.id }} />}
      </div>
      {wsDialog && <CreateWorkspaceDialog preselect={[repo.id]} onClose={() => setWsDialog(false)} />}
    </div>
  );
}
