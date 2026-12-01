import { useEffect } from "react";
import { useStore } from "./lib/store";
import { useTerms } from "./lib/terminal";
import { useFiles } from "./lib/files";
import { Sidebar } from "./components/Sidebar";
import { Toasts } from "./components/Toasts";
import { DialogHost } from "./components/Dialogs";
import { CommitDialogHost } from "./components/CommitDialog";
import { ContextMenuHost } from "./components/ContextMenu";
import { DiffModalHost } from "./components/DiffModal";
import { RepoView } from "./views/RepoView";
import { WorkspaceView } from "./views/WorkspaceView";
import { WorktreeView } from "./views/WorktreeView";
import { samePath } from "./lib/util";
import { Icon } from "./components/Icon";
import { Loading } from "./components/Loading";

export default function App() {
  const { loaded, init, selection, repos, workspaces, layout, worktrees, gitTick, loadWorktrees } = useStore();
  useEffect(() => {
    init();
  }, [init]);
  // Worktree lists feed the worktree layout and worktree views; git actions may change them.
  const needWorktrees = layout === "worktree" || selection?.kind === "worktree";
  useEffect(() => {
    if (loaded && needWorktrees) loadWorktrees();
  }, [loaded, needWorktrees, repos, gitTick, loadWorktrees]);
  // Close the terminals and open files of repositories / workspaces / worktrees that were removed.
  useEffect(() => {
    if (!loaded) return;
    const live = new Set([...repos.map((r) => `repo:${r.id}`), ...workspaces.map((w) => `workspace:${w.id}`)]);
    // Worktrees are only known once every repo's list is loaded; until then keep their state.
    const lists = repos.every((r) => worktrees[r.id]) ? Object.values(worktrees).flat() : null;
    const alive = (key: string) =>
      live.has(key) || (key.startsWith("worktree:") && (!lists || lists.some((w) => w.exists && samePath(w.path, key.slice("worktree:".length)))));
    const terms = useTerms.getState();
    for (const key of Object.keys(terms.scopes)) if (!alive(key)) terms.dropScope(key);
    const files = useFiles.getState();
    for (const key of Object.keys(files.scopes)) if (!alive(key)) files.dropScope(key);
  }, [loaded, repos, workspaces, worktrees]);

  const repo = selection?.kind === "repo" ? repos.find((r) => r.id === selection.id) : undefined;
  const ws = selection?.kind === "workspace" ? workspaces.find((w) => w.id === selection.id) : undefined;

  return (
    <div className="app">
      <Sidebar />
      <main className="main">
        {!loaded ? (
          <Loading className="fill" />
        ) : repo ? (
          <RepoView key={repo.id} repo={repo} />
        ) : ws ? (
          <WorkspaceView key={ws.id} ws={ws} />
        ) : selection?.kind === "worktree" ? (
          <WorktreeView key={selection.id} path={selection.id} />
        ) : (
          <div className="placeholder">
            <Icon name="workspace" size={42} />
            <h3>欢迎使用 Orion Code</h3>
            <div className="muted">导入仓库，组建工作区，与本地 Claude Code / Codex 协作开发。</div>
            <div className="muted small">从左侧「仓库」旁的 + 开始</div>
          </div>
        )}
      </main>
      <Toasts />
      <DialogHost />
      <CommitDialogHost />
      <ContextMenuHost />
      <DiffModalHost />
    </div>
  );
}
