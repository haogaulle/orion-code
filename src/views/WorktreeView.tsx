import { useState } from "react";
import { api } from "../lib/api";
import { findWorktree, run, scopeKey, useStore } from "../lib/store";
import { paneCount, useTerms } from "../lib/terminal";
import { dirtyCount, useFiles } from "../lib/files";
import type { Scope } from "../lib/types";
import { baseName, effectiveWorkDir } from "../lib/util";
import { MenuItem, openMenu } from "../components/ContextMenu";
import { confirmDialog, promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { Loading } from "../components/Loading";
import { OpenWith } from "../components/OpenWith";
import { RunButton, type RunTarget } from "../components/RunConfigs";
import { AddToWorkspaceDialog, WorkDirDialog } from "../components/WorktreeDialogs";
import { BranchesView } from "./BranchesView";
import { ChangesView } from "./ChangesView";
import { FilesView } from "./FilesView";
import { useOverview } from "./RepoView";
import { ScopeLayout } from "./ScopeLayout";
import { SessionsView } from "./SessionsView";
import { TerminalPanel } from "./TerminalPanel";


/**
 * One linked worktree of an imported repository as a unit of work of its own:
 * AI sessions, files, terminal, history and changes all rooted at the worktree
 * (or its configured working directory inside a monorepo).
 */
export function WorktreeView({ path }: { path: string }) {
  const worktrees = useStore((s) => s.worktrees);
  const repos = useStore((s) => s.repos);
  const found = findWorktree(worktrees, path);
  const repo = repos.find((r) => r.id === found?.repoId);
  const allLoaded = repos.every((r) => worktrees[r.id]);
  const scope: Scope = { kind: "worktree", id: path };
  const [adopting, setAdopting] = useState(false);
  const [editingWorkDir, setEditingWorkDir] = useState(false);
  const o = useOverview(found?.entry.exists ? path : "");
  const select = useStore((s) => s.select);
  const refresh = useStore((s) => s.refresh);
  const loadWorktrees = useStore((s) => s.loadWorktrees);
  const bumpGit = useStore((s) => s.bumpGit);
  const sessions = useStore((s) => s.sessions.filter((x) => x.scope.kind === "worktree" && x.scope.id === path).length);
  const termKey = scopeKey(scope);
  const terms = useTerms((s) => paneCount(s.scopes[termKey]));
  const unsaved = useFiles((s) => dirtyCount(s.scopes[termKey]));

  if (!found || !repo) {
    if (!allLoaded) return <Loading className="fill" />;
    return (
      <div className="placeholder">
        <Icon name="folder" size={42} />
        <h3>工作树不存在</h3>
        <div className="muted mono small">{path}</div>
        <div className="muted small">它可能已被删除或移动，或所属仓库已从 Orion Code 中移除</div>
        <button className="btn" onClick={() => select(null)}>关闭</button>
      </div>
    );
  }

  const w = found.entry;
  const name = baseName(w.path);
  const effectivePath = effectiveWorkDir(w.path, w.workDir);
  const activeDir = w.workDirExists ? effectivePath : w.path;
  // Run configurations come from the repository and run relative to the worktree root.
  const runs: RunTarget[] = w.exists ? [{ repo, base: w.path }] : [];
  const act = async (action: Parameters<typeof api.worktreeAction>[1]) => {
    const r = await run(() => api.worktreeAction(repo.path, action));
    if (!r) return;
    useStore.getState().toast(r.message, r.message.includes("未删除") ? "info" : "success");
    await Promise.all([refresh(), loadWorktrees(repo.id)]);
    if (action.op === "remove") select({ kind: "repo", id: repo.id });
    else if (r.path) select({ kind: "worktree", id: r.path });
    bumpGit();
  };

  const saveWorkDir = async (wd: string | null) => {
    const r = await api.worktreeAction(repo.path, { op: "setWorkDir", path: w.path, workDir: wd });
    useStore.getState().toast(r.message, "success");
    await Promise.all([refresh(), loadWorktrees(repo.id)]);
    bumpGit();
    return true;
  };

  const remove = async () => {
    const r = await confirmDialog({
      title: w.exists ? "删除工作树" : "删除失效记录",
      message: `删除工作树「${name}」？\n${w.path}\n\n该工作树下的 AI 会话记录也会一并删除。${w.workspaces.length ? `\n\n它属于工作区「${w.workspaces.map((x) => x.name).join("」「")}」，删除后也会从${w.workspaces.length > 1 ? "这些" : "该"}工作区移除。` : ""}`,
      danger: true,
      okText: "删除",
      checkboxes: [w.exists && `强制删除（丢弃未提交的改动${w.locked ? "，并忽略锁定" : ""}）`, w.branch ? `同时删除分支 ${w.branch}` : false],
    });
    if (r.ok) act({ op: "remove", path: w.path, force: !w.exists || r.checks[0], deleteBranch: !!w.branch && r.checks[1] });
  };

  const menu: MenuItem[] = [
    { label: w.workDir ? "修改工作目录…" : "设置工作目录…", disabled: w.isMain || !w.exists, onClick: () => setEditingWorkDir(true) },
    { separator: true },
    { label: w.workDir ? "复制工作目录路径" : "复制路径", onClick: () => navigator.clipboard.writeText(effectivePath) },
    ...(w.workDir ? [{ label: "复制工作树根路径", onClick: () => navigator.clipboard.writeText(w.path) }] : []),
    { label: `打开源仓库「${repo.name}」`, onClick: () => select({ kind: "repo", id: repo.id }) },
    ...w.workspaces.map((x) => ({ label: `前往工作区「${x.name}」`, onClick: () => select({ kind: "workspace", id: x.id }) })),
    { separator: true },
    w.locked
      ? { label: "解锁", onClick: () => act({ op: "unlock", path: w.path }) }
      : {
          label: "锁定…",
          disabled: w.isMain,
          onClick: async () => {
            const reason = await promptDialog({ title: "锁定工作树", label: "锁定原因（可选）", placeholder: "例如：位于移动硬盘上", allowEmpty: true, okText: "锁定" });
            if (reason !== null) act({ op: "lock", path: w.path, reason });
          },
        },
    {
      label: "移动…",
      disabled: w.isMain || !w.exists,
      onClick: async () => {
        const to = await promptDialog({ title: "移动工作树", label: "新目录（绝对路径，必须不存在或为空）", initial: w.path, okText: "移动" });
        if (to && to.trim() !== w.path) act({ op: "move", path: w.path, newPath: to.trim() });
      },
    },
    { label: "加入工作区…", disabled: !w.exists, onClick: () => setAdopting(true) },
    { separator: true },
    { label: w.exists ? "删除工作树…" : "删除失效记录", danger: true, disabled: w.isMain, onClick: remove },
  ];

  const termPlaces = w.workDir && w.workDirExists
    ? [
        { path: effectivePath, label: w.workDir },
        { path: w.path, label: `${name}（根目录）` },
      ]
    : [{ path: w.path, label: name }];

  return (
    <div className="view">
      <header className="view-head">
        <div className="view-title">
          <Icon name="folder" size={18} />
          <h2>{name}</h2>
          <span className="pill" title="当前分支">
            <Icon name="branch" size={12} /> {o?.branch ?? w.branch ?? `detached ${o?.head ?? w.shortHead ?? ""}`}
            {!!o?.ahead && <span className="badge">↑{o.ahead}</span>}
            {!!o?.behind && <span className="badge">↓{o.behind}</span>}
          </span>
          {w.workDir && (
            <button
              className={`pill pill-btn${w.workDirExists ? "" : " danger"}`}
              title={w.workDirExists ? `当前工作目录：${effectivePath}\n点击修改` : `工作目录不存在：${effectivePath}\n点击修改或恢复为根目录`}
              onClick={() => setEditingWorkDir(true)}
            >
              <Icon name="folder" size={12} /> {w.workDir}{!w.workDirExists && "（不存在）"}
            </button>
          )}
          {o && o.changes > 0 && <span className="pill warn">{o.changes} 处改动</span>}
          {w.locked && <span className="pill warn" title={w.lockReason ?? undefined}>已锁定</span>}
          {w.workspaces.map((x) => <span key={x.id} className="pill" title="所属工作区"><Icon name="workspace" size={12} /> {x.name}</span>)}
          {!w.exists && <span className="pill danger">目录不存在</span>}
        </div>
        <div
          className="view-sub mono ellipsis"
          title={w.workDir ? `工作目录：${effectivePath}\n工作树根目录：${w.path}\n源仓库：${repo.name}` : w.path}
        >
          {w.workDir ? `${effectivePath}  ·  ${repo.name} 的工作树` : `${w.path}  ·  ${repo.name} 的工作树`}
        </div>
        <div className="view-actions">
          <RunButton termKey={termKey} targets={runs} />
          <OpenWith path={activeDir} />
          {!w.isMain && w.exists && (
            <button
              className="btn sm"
              title={w.workDir ? `修改工作目录（当前：${w.workDir}）` : "为该工作树指定子目录作为工作目录"}
              onClick={() => setEditingWorkDir(true)}
            >
              <Icon name="folder" size={14} /> {w.workDir ? "工作目录" : "设置工作目录"}
            </button>
          )}
          <button className="btn sm" onClick={() => select({ kind: "repo", id: repo.id })}><Icon name="repo" size={14} /> 源仓库</button>
          <button className="icon-btn" onClick={(e) => openMenu(e, menu)}><Icon name="more" size={16} /></button>
        </div>
      </header>
      {w.exists && w.workDir && !w.workDirExists && (
        <div className="workdir-warn">
          <span className="grow">
            工作目录 <code className="mono">{w.workDir}</code> 在当前分支中不存在（文件与终端暂时回退到工作树根目录）
          </span>
          <button className="btn xs" onClick={() => setEditingWorkDir(true)}>修改工作目录…</button>
          <button className="btn xs" onClick={() => act({ op: "setWorkDir", path: w.path, workDir: null })}>恢复为根目录</button>
        </div>
      )}
      {!w.exists ? (
        <div className="placeholder">
          <Icon name="folder" size={42} />
          <h3>工作树目录不存在</h3>
          <div className="muted small">{w.prunableReason ?? "目录可能已被手动删除"}，可在右上角菜单中删除这条失效记录</div>
        </div>
      ) : (
        <ScopeLayout
          id={`wt.${path}`}
          termKey={termKey}
          counts={{ sessions, files: unsaved, changes: o?.changes, terminal: terms }}
          render={(tab, show) => {
            const openTerminal = (p: string, label: string) => {
              useTerms.getState().newTab(termKey, p, label);
              show("terminal");
            };
            return (
              <>
                {tab === "sessions" && <SessionsView scope={scope} />}
                {tab === "files" && (
                  <FilesView
                    scope={scope}
                    root={activeDir}
                    rootName={w.workDir && w.workDirExists ? baseName(effectivePath) : name}
                    onTerminal={openTerminal}
                  />
                )}
                {tab === "history" && <BranchesView path={w.path} />}
                {tab === "changes" && <ChangesView scope={scope} />}
                {tab === "terminal" && <TerminalPanel scope={termKey} places={termPlaces} runs={runs} />}
              </>
            );
          }}
        />
      )}
      {adopting && <AddToWorkspaceDialog wt={w} onClose={() => setAdopting(false)} onSubmit={(wsId) => act({ op: "addToWorkspace", path: w.path, workspaceId: wsId })} />}
      {editingWorkDir && <WorkDirDialog wt={w} onClose={() => setEditingWorkDir(false)} onSubmit={saveWorkDir} />}
    </div>
  );
}
