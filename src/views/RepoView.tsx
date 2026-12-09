import { useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import { run, scopeKey, useStore } from "../lib/store";
import { paneCount, useTerms } from "../lib/terminal";
import { dirtyCount, useFiles } from "../lib/files";
import type { Repo, RepoOverview } from "../lib/types";
import { openMenu } from "../components/ContextMenu";
import { CreateWorkspaceDialog } from "../components/CreateWorkspaceDialog";
import { confirmOk } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { OpenWith } from "../components/OpenWith";
import { RunButton, type RunTarget } from "../components/RunConfigs";
import { BranchesView } from "./BranchesView";
import { ChangesView } from "./ChangesView";
import { FilesView } from "./FilesView";
import { SessionsView } from "./SessionsView";
import { TerminalPanel } from "./TerminalPanel";

import { ScopeLayout } from "./ScopeLayout";

/** Switch to the Files tab when something (e.g. the changes list) opens a file in this scope. */
export function useFilesShow(key: string, setTab: (t: any) => void) {
  const req = useFiles((s) => s.scopes[key]?.showReq ?? 0);
  const seen = useRef(req);
  useEffect(() => {
    if (req !== seen.current) {
      seen.current = req;
      setTab("files");
    }
  }, [req, setTab]);
}

/** Ctrl+` shows the terminal tab, and returns to the previous tab when pressed again. */
export function useTerminalToggle(tab: string, setTab: (t: any) => void) {
  const prev = useRef(tab === "terminal" ? "sessions" : tab);
  useEffect(() => {
    if (tab !== "terminal") prev.current = tab;
  }, [tab]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey && e.code === "Backquote") {
        e.preventDefault();
        setTab(tab === "terminal" ? prev.current : "terminal");
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [tab, setTab]);
}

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
  const [wsDialog, setWsDialog] = useState(false);
  const o = useOverview(repo.path);
  const refresh = useStore((s) => s.refresh);
  const select = useStore((s) => s.select);
  const sessions = useStore((s) => s.sessions.filter((x) => x.scope.kind === "repo" && x.scope.id === repo.id).length);
  const termKey = scopeKey({ kind: "repo", id: repo.id });
  const terms = useTerms((s) => paneCount(s.scopes[termKey]));
  const unsaved = useFiles((s) => dirtyCount(s.scopes[termKey]));
  const runs: RunTarget[] = [{ repo, base: repo.path }];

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
          <RunButton termKey={termKey} targets={runs} />
          <OpenWith path={repo.path} />
          <button className="btn sm" onClick={() => setWsDialog(true)}><Icon name="workspace" size={14} /> 创建工作区</button>
          <button className="icon-btn" onClick={(e) => openMenu(e, [{ label: "移除仓库", danger: true, onClick: remove }])}><Icon name="more" size={16} /></button>
        </div>
      </header>
      <ScopeLayout
        id={`repo.${repo.id}`}
        termKey={termKey}
        counts={{ sessions, files: unsaved, changes: o?.changes, terminal: terms }}
        render={(tab, show) => {
          const openTerminal = (path: string, label: string) => {
            useTerms.getState().newTab(termKey, path, label);
            show("terminal");
          };
          return (
            <>
              {tab === "sessions" && <SessionsView scope={{ kind: "repo", id: repo.id }} />}
              {tab === "files" && <FilesView scope={{ kind: "repo", id: repo.id }} root={repo.path} rootName={repo.name} onTerminal={openTerminal} />}
              {tab === "history" && <BranchesView path={repo.path} />}
              {tab === "changes" && <ChangesView scope={{ kind: "repo", id: repo.id }} />}
              {tab === "terminal" && <TerminalPanel scope={termKey} places={[{ path: repo.path, label: repo.name }]} runs={runs} />}
            </>
          );
        }}
      />
      {wsDialog && <CreateWorkspaceDialog preselect={[repo.id]} onClose={() => setWsDialog(false)} />}
    </div>
  );
}
