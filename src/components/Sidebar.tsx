import { BotAvatar } from "./BotAvatar";
import { Fragment, useEffect, useState, type MouseEvent } from "react";
import { api } from "../lib/api";
import { linkedWorktrees, pinKey, run, scopeKey, sortPinned, unreadIn, useStore } from "../lib/store";
import { isMac, paneCount, paneLive, scopePanes, useTerms } from "../lib/terminal";
import { useResolvedTheme, useThemePref } from "../lib/theme";
import type { Repo, Scope, ThemePref, WorktreeEntry } from "../lib/types";
import { baseName, effectiveWorkDir, effectiveWorkDirs, formatWorkDirsSummary, samePath } from "../lib/util";
import { MenuItem, openMenu } from "./ContextMenu";
import { confirmOk } from "./Dialogs";
import { CreateWorkspaceDialog } from "./CreateWorkspaceDialog";
import { Icon } from "./Icon";
import { ImportRepoDialog } from "./ImportRepoDialog";
import { SettingsDialog } from "./SettingsDialog";
import { AddToWorkspaceDialog, AddWorktreeDialog, WorkDirDialog } from "./WorktreeDialogs";

/** Marks finished sessions of a scope that have not been looked at yet. */
function UnreadBadge({ n }: { n: number }) {
  if (n === 0) return null;
  return (
    <span className="unread-badge" title={`${n} 个会话已完成，尚未查看`}>
      {n}
    </span>
  );
}

/** Open terminals of a scope; clicking it shows that scope's terminal. */
function TermBadge({ scope }: { scope: Scope }) {
  const key = scopeKey(scope);
  const n = useTerms((s) => paneCount(s.scopes[key]));
  const running = useTerms((s) => scopePanes(s.scopes[key]).some(({ pane }) => s.meta[pane]?.run && paneLive(s.meta[pane])));
  if (n === 0) return null;
  return (
    <button
      className={`term-badge${running ? " running" : ""}`}
      title={`${n} 个打开的终端${running ? "（有命令在运行）" : ""}，点击查看`}
      onClick={(e) => {
        e.stopPropagation();
        useStore.getState().select(scope);
        useTerms.getState().reveal(key);
      }}
    >
      <Icon name="terminal" size={10} />
      {n}
    </button>
  );
}

/** Close every terminal of a scope, asking first when project commands are still running in them. */
async function closeScopeTerminals(scope: Scope, name: string) {
  const key = scopeKey(scope);
  const st = useTerms.getState();
  const running = scopePanes(st.scopes[key]).filter(({ pane }) => {
    const m = st.meta[pane];
    return m?.run && m.runState !== "done";
  }).length;
  if (running > 0) {
    const ok = await confirmOk({
      title: `关闭「${name}」的全部终端`,
      message: `其中 ${running} 个终端仍在运行项目命令，关闭会结束这些命令。`,
      danger: true,
      okText: "全部关闭",
    });
    if (!ok) return;
  }
  useTerms.getState().closeScope(key);
}

/** Context-menu entry that closes all terminals of a scope; disabled when it has none. */
function closeTermsItem(scope: Scope, name: string): MenuItem {
  const n = paneCount(useTerms.getState().scopes[scopeKey(scope)]);
  return { label: `关闭全部终端${n ? `（${n}）` : ""}`, danger: n > 0, disabled: n === 0, onClick: () => closeScopeTerminals(scope, name) };
}

/** Context-menu entry that pins or unpins a scope within its sidebar category. */
function pinMenuItem(scope: Scope, pinned: boolean, togglePin: (s: Scope) => void): MenuItem {
  return { label: pinned ? "取消置顶" : "置顶", onClick: () => togglePin(scope) };
}

/** Pin toggle button on a sidebar item: shown on hover when unpinned, always visible when pinned. */
function PinButton({ pinned, onToggle }: { pinned: boolean; onToggle: () => void }) {
  return (
    <button
      className={`icon-btn side-pin${pinned ? " on" : ""}`}
      title={pinned ? "取消置顶" : "置顶"}
      aria-label={pinned ? "取消置顶" : "置顶"}
      aria-pressed={pinned}
      onClick={(e) => {
        e.stopPropagation();
        onToggle();
      }}
    >
      <Icon name="pin" size={12} />
    </button>
  );
}

const COLLAPSED_KEY = "orion.sidebarCollapsed";
const TOGGLE_HINT = isMac ? "⌘B" : "Ctrl+B";

/** Collapsed state of the sidebar, kept across restarts; Ctrl+B (⌘B on macOS) toggles it from anywhere. */
function useCollapsed(): [boolean, () => void] {
  const [collapsed, setCollapsed] = useState(() => {
    try {
      return localStorage.getItem(COLLAPSED_KEY) === "1";
    } catch {
      return false;
    }
  });
  const toggle = () => setCollapsed((c) => !c);
  useEffect(() => {
    try {
      localStorage.setItem(COLLAPSED_KEY, collapsed ? "1" : "0");
    } catch {
      /* ignore */
    }
  }, [collapsed]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
      if (mod && !e.altKey && !e.shiftKey && e.code === "KeyB" && !e.repeat) {
        // Capture phase, so the editor and the terminal do not get it first.
        e.preventDefault();
        e.stopPropagation();
        setCollapsed((c) => !c);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);
  return [collapsed, toggle];
}

const THEME_LABELS: Record<ThemePref, string> = { system: "跟随系统", light: "浅色", dark: "深色" };

/** Quick dark/light toggle in the sidebar footer; right-click picks 跟随系统 / 浅色 / 深色. */
function ThemeToggleButton({ size = 15, className = "icon-btn side-theme" }: { size?: number; className?: string }) {
  const pref = useThemePref();
  const resolved = useResolvedTheme();
  const setTheme = useStore((s) => s.setTheme);
  const next: ThemePref = resolved === "dark" ? "light" : "dark";
  const currentDesc = pref === "system" ? `跟随系统（当前${resolved === "dark" ? "深色" : "浅色"}）` : THEME_LABELS[pref];
  const title = `外观主题：${currentDesc}\n单击切换为${THEME_LABELS[next]}模式，右键选择主题模式`;
  const onMenu = (e: MouseEvent) =>
    openMenu(e, [
      { label: `${pref === "system" ? "✓ " : "\u2003"}跟随系统`, onClick: () => setTheme("system") },
      { label: `${pref === "light" ? "✓ " : "\u2003"}浅色模式`, onClick: () => setTheme("light") },
      { label: `${pref === "dark" ? "✓ " : "\u2003"}深色模式`, onClick: () => setTheme("dark") },
    ]);
  return (
    <button
      className={className}
      title={title}
      aria-label={`切换为${THEME_LABELS[next]}模式`}
      onClick={() => setTheme(next)}
      onContextMenu={onMenu}
    >
      <Icon name={resolved === "dark" ? "sun" : "moon"} size={size} />
    </button>
  );
}

export function Sidebar() {
  const botOpen = useStore((s) => s.botOpen);
  const toggleBot = useStore((s) => s.botOpen ? s.hideBot : s.showBot);
  const repos = useStore((s) => s.repos);
  const workspaces = useStore((s) => s.workspaces);
  const sessions = useStore((s) => s.sessions);
  const selection = useStore((s) => s.botOpen ? null : s.selection);
  const select = useStore((s) => s.select);
  const pinned = useStore((s) => s.pinned);
  const togglePin = useStore((s) => s.togglePin);
  const [dialog, setDialog] = useState<"import" | "workspace" | "settings" | null>(null);
  const [addingWt, setAddingWt] = useState<Repo | null>(null);
  const [filter, setFilter] = useState("");
  const [collapsed, toggleCollapsed] = useCollapsed();

  const pinnedSet = new Set(pinned);
  const isPinned = (s: Scope) => pinnedSet.has(pinKey(s));

  const running = (kind: "repo" | "workspace", id: string) =>
    sessions.some((s) => s.scope.kind === kind && s.scope.id === id && s.status === "running");
  const f = filter.toLowerCase();

  const wsSorted = sortPinned(
    workspaces.filter((w) => w.name.toLowerCase().includes(f)),
    pinned,
    (w) => ({ kind: "workspace", id: w.id }),
  );
  const repoSorted = sortPinned(
    repos.filter((r) => r.name.toLowerCase().includes(f)),
    pinned,
    (r) => ({ kind: "repo", id: r.id }),
  );

  const repoMenu = (r: Repo): MenuItem[] => {
    const scope: Scope = { kind: "repo", id: r.id };
    return [
      pinMenuItem(scope, isPinned(scope), togglePin),
      { separator: true },
      { label: "新建工作树…", onClick: () => setAddingWt(r) },
      { separator: true },
      ...(useStore.getState().settings?.openers ?? []).map((o) => ({ label: `用 ${o.name} 打开`, onClick: () => run(() => api.openPath(r.path, o.id)) })),
      { label: "在文件管理器中打开", onClick: () => run(() => api.openPath(r.path, "explorer")) },
      { separator: true },
      closeTermsItem(scope, r.name),
    ];
  };

  const dialogs = (
    <>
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
    </>
  );

  if (collapsed) {
    return (
      <aside className="sidebar collapsed">
        <div className="logo" title="Orion Code">✦</div>
        <button className="icon-btn" title={`展开侧边栏 (${TOGGLE_HINT})`} onClick={toggleCollapsed}>
          <Icon name="sidebar" size={16} />
        </button>
        <button className="icon-btn bot-icon" title="Nova · 全局对话" aria-pressed={botOpen} onClick={toggleBot}>
          <BotAvatar />
        </button>
        <div className="grow" />
        <ThemeToggleButton size={16} className="icon-btn" />
        <button className="icon-btn" title="设置" onClick={() => setDialog("settings")}>
          <Icon name="settings" size={16} />
        </button>
        {dialogs}
      </aside>
    );
  }

  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="logo">✦</div>
        <span className="grow">Orion Code</span>
        <button className="icon-btn" title={`收起侧边栏 (${TOGGLE_HINT})`} onClick={toggleCollapsed}>
          <Icon name="sidebar" size={15} />
        </button>
      </div>
      <button className={`side-item bot-link${botOpen ? " active" : ""}`} aria-pressed={botOpen} onClick={toggleBot}>
        <BotAvatar size={28} />
        Nova
        <span className="grow" />
        <small>全局对话</small>
        <Icon name="chevron" size={13} />
      </button>
      <div className="side-search">
        <Icon name="search" size={13} />
        <input placeholder="搜索工作区 / 工作树 / 仓库" value={filter} onChange={(e) => setFilter(e.target.value)} />
      </div>

      <div className="side-section side-ws">
        <div className="side-head">
          <span>工作区</span>
          <button className="icon-btn" title="新建工作区" onClick={() => setDialog("workspace")}><Icon name="plus" size={14} /></button>
        </div>
        {wsSorted.items.map((w, idx) => {
          const scope: Scope = { kind: "workspace", id: w.id };
          const p = isPinned(scope);
          return (
            <Fragment key={w.id}>
              {idx === wsSorted.pinnedCount && wsSorted.pinnedCount > 0 && <div className="side-pin-sep" />}
              <div
                className={`side-item ${selection?.kind === "workspace" && selection.id === w.id ? "active" : ""} ${p ? "pinned" : ""}`}
                onClick={() => select(scope)}
                onContextMenu={(e) =>
                  openMenu(e, [
                    pinMenuItem(scope, p, togglePin),
                    { separator: true },
                    closeTermsItem(scope, w.name),
                  ])
                }
              >
                <Icon name="workspace" size={15} />
                <div className="side-text">
                  <div className="ellipsis">{w.name}</div>
                  <div className="side-sub ellipsis">{w.items.map((i) => i.name).join(" · ") || "空"}</div>
                </div>
                <TermBadge scope={scope} />
                <UnreadBadge n={unreadIn(sessions, "workspace", w.id)} />
                {running("workspace", w.id) && <span className="pulse" title="有会话正在运行" />}
                <PinButton pinned={p} onToggle={() => togglePin(scope)} />
              </div>
            </Fragment>
          );
        })}
        {workspaces.length === 0 && <div className="side-empty">把任意仓库和工作树组合成工作区（原地引用，不移动）</div>}
      </div>

      <WorktreeSection filter={f} onAdd={setAddingWt} />

      <div className="side-section grow">
        <div className="side-head">
          <span>仓库</span>
          <button className="icon-btn" title="导入仓库" onClick={() => setDialog("import")}><Icon name="plus" size={14} /></button>
        </div>
        {repoSorted.items.map((r, idx) => {
          const scope: Scope = { kind: "repo", id: r.id };
          const p = isPinned(scope);
          return (
            <Fragment key={r.id}>
              {idx === repoSorted.pinnedCount && repoSorted.pinnedCount > 0 && <div className="side-pin-sep" />}
              <div
                className={`side-item ${selection?.kind === "repo" && selection.id === r.id ? "active" : ""} ${p ? "pinned" : ""}`}
                onClick={() => select(scope)}
                onContextMenu={(e) => openMenu(e, repoMenu(r))}
                title={`${r.path}\n右键可置顶、新建工作树、关闭全部终端`}
              >
                <Icon name="repo" size={15} />
                <div className="side-text">
                  <div className="ellipsis">{r.name}</div>
                </div>
                <TermBadge scope={scope} />
                <UnreadBadge n={unreadIn(sessions, "repo", r.id)} />
                {running("repo", r.id) && <span className="pulse" title="有会话正在运行" />}
                <PinButton pinned={p} onToggle={() => togglePin(scope)} />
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
            </Fragment>
          );
        })}
        {repos.length === 0 && <div className="side-empty">通过本地目录或 Git 链接导入仓库</div>}
      </div>

      <div className="side-foot">
        <button className="btn ghost" onClick={() => setDialog("settings")}><Icon name="settings" size={15} /> 设置</button>
        <ThemeToggleButton />
      </div>

      {dialogs}
    </aside>
  );
}

const REPO_FILTER_KEY = "orion.wtRepoFilter";

/**
 * The 工作树 section: a flat list of the linked worktrees of every imported
 * repo, narrowed by the repo filter in its header. Each one opens as a unit of
 * work of its own (sessions, files, terminal…).
 */
function WorktreeSection({ filter, onAdd }: { filter: string; onAdd: (r: Repo) => void }) {
  const repos = useStore((s) => s.repos);
  const worktrees = useStore((s) => s.worktrees);
  const sessions = useStore((s) => s.sessions);
  const selection = useStore((s) => s.botOpen ? null : s.selection);
  const select = useStore((s) => s.select);
  const loadWorktrees = useStore((s) => s.loadWorktrees);
  const refresh = useStore((s) => s.refresh);
  const bumpGit = useStore((s) => s.bumpGit);
  const pinned = useStore((s) => s.pinned);
  const togglePin = useStore((s) => s.togglePin);
  const [adopting, setAdopting] = useState<{ repo: Repo; w: WorktreeEntry } | null>(null);
  const [editingWorkDir, setEditingWorkDir] = useState<{ repo: Repo; w: WorktreeEntry } | null>(null);
  const adopt = async (repo: Repo, w: WorktreeEntry, workspaceId: string) => {
    const r = await run(() => api.worktreeAction(repo.path, { op: "addToWorkspace", path: w.path, workspaceId }));
    if (!r) return;
    useStore.getState().toast(r.message, "success");
    await Promise.all([refresh(), loadWorktrees(repo.id)]);
    bumpGit();
  };
  const saveWorkDirs = async (repo: Repo, w: WorktreeEntry, workDirs: string[]) => {
    const r = await api.worktreeAction(repo.path, { op: "setWorkDirs", path: w.path, workDirs });
    useStore.getState().toast(r.message, "success");
    await Promise.all([refresh(), loadWorktrees(repo.id)]);
    bumpGit();
    return true;
  };
  const [repoFilter, setRepoFilterState] = useState<string>(() => {
    try {
      return localStorage.getItem(REPO_FILTER_KEY) ?? "";
    } catch {
      return "";
    }
  });
  const setRepoFilter = (id: string) => {
    setRepoFilterState(id);
    try {
      localStorage.setItem(REPO_FILTER_KEY, id);
    } catch {
      /* ignore */
    }
  };
  // A filtered repo that was removed falls back to all repos.
  const filterRepo = repos.find((r) => r.id === repoFilter);

  // Pick up worktrees created or removed outside the app when the window regains focus.
  useEffect(() => {
    const onFocus = () => loadWorktrees();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [loadWorktrees]);

  const isRunning = (path: string) => sessions.some((s) => s.status === "running" && s.scope.kind === "worktree" && samePath(s.scope.id, path));

  const pinnedSet = new Set(pinned);
  const all = (filterRepo ? [filterRepo] : repos).flatMap((r) => linkedWorktrees(r, worktrees[r.id]).map((w) => ({ repo: r, w })));
  const shown = filter ? all.filter(({ repo, w }) => repo.name.toLowerCase().includes(filter) || wtMatches(w, filter)) : all;
  const wtSorted = sortPinned(shown, pinned, ({ w }) => ({ kind: "worktree", id: w.path }));
  const multiRepo = !filterRepo && repos.length > 1;

  const pickRepo = (e: MouseEvent) =>
    openMenu(e, [
      { label: `${!filterRepo ? "✓ " : "\u2003"}全部仓库`, onClick: () => setRepoFilter("") },
      { separator: true },
      ...repos.map((r) => {
        const n = linkedWorktrees(r, worktrees[r.id]).length;
        return { label: `${filterRepo?.id === r.id ? "✓ " : "\u2003"}${r.name}${n ? `（${n}）` : ""}`, onClick: () => setRepoFilter(r.id) };
      }),
    ]);

  const add = (e: MouseEvent) => {
    if (filterRepo) return onAdd(filterRepo);
    if (repos.length === 1) return onAdd(repos[0]);
    openMenu(e, [{ label: "在哪个仓库中新建工作树？", disabled: true }, ...repos.map((r) => ({ label: r.name, onClick: () => onAdd(r) }))]);
  };

  return (
    <div className="side-section side-wt">
      <div className="side-head">
        <span className="side-head-title">
          工作树{all.length > 0 && <span className="side-count">{all.length}</span>}
        </span>
        <button className={`side-filter ${filterRepo ? "on" : ""}`} disabled={repos.length === 0} title="按仓库筛选工作树" onClick={pickRepo}>
          <span className="ellipsis">{filterRepo?.name ?? "全部仓库"}</span>
          <Icon name="chevron" size={10} className="caret" />
        </button>
        <button className="icon-btn" title={filterRepo ? `在 ${filterRepo.name} 中新建工作树` : "新建工作树"} disabled={repos.length === 0} onClick={add}>
          <Icon name="plus" size={14} />
        </button>
      </div>
      {wtSorted.items.map(({ repo, w }, idx) => {
        const scope: Scope = { kind: "worktree", id: w.path };
        const p = pinnedSet.has(pinKey(scope));
        const dirs = w.workDirs ?? [];
        const missingDirs = w.missingWorkDirs ?? [];
        const missingSet = new Set(missingDirs);
        const allEff = effectiveWorkDirs(w.path, dirs);
        const dirSummary = formatWorkDirsSummary(dirs);
        const subText = dirSummary ? (multiRepo ? `${repo.name} · ${dirSummary}` : dirSummary) : multiRepo ? `${repo.name} · ${baseName(w.path)}` : baseName(w.path);
        const dirTitle = dirs.length
          ? `工作目录：\n${dirs.map((d, i) => `  ${dirs.length > 1 && i === 0 ? "[主] " : ""}${d}${missingSet.has(d) ? "（不存在）" : ""}: ${effectiveWorkDir(w.path, d)}`).join("\n")}\n工作树根目录：${w.path}`
          : w.path;
        return (
          <Fragment key={w.path}>
            {idx === wtSorted.pinnedCount && wtSorted.pinnedCount > 0 && <div className="side-pin-sep" />}
            <div
              className={`side-item wt-item ${selection?.kind === "worktree" && samePath(selection.id, w.path) ? "active" : ""} ${w.exists ? "" : "missing"} ${p ? "pinned" : ""}`}
              onClick={() => select(scope)}
              onContextMenu={(e) =>
                openMenu(e, [
                  pinMenuItem(scope, p, togglePin),
                  { separator: true },
                  { label: dirs.length > 0 ? "修改工作目录…" : "设置工作目录…", disabled: !w.exists, onClick: () => setEditingWorkDir({ repo, w }) },
                  { label: "打开源仓库", onClick: () => select({ kind: "repo", id: repo.id }) },
                  { label: `只看 ${repo.name} 的工作树`, disabled: filterRepo?.id === repo.id, onClick: () => setRepoFilter(repo.id) },
                  { label: `在 ${repo.name} 中新建工作树…`, onClick: () => onAdd(repo) },
                  { separator: true },
                  ...w.workspaces.map((x) => ({ label: `前往工作区「${x.name}」`, onClick: () => select({ kind: "workspace", id: x.id }) })),
                  { label: "加入工作区…", disabled: !w.exists, onClick: () => setAdopting({ repo, w }) },
                  ...(dirs.length > 1
                    ? [
                        { label: "复制全部工作目录路径", onClick: () => navigator.clipboard.writeText(allEff.join("\n")) },
                        { label: "复制工作树根路径", onClick: () => navigator.clipboard.writeText(w.path) },
                      ]
                    : dirs.length === 1
                      ? [
                          { label: "复制工作目录路径", onClick: () => navigator.clipboard.writeText(allEff[0]) },
                          { label: "复制工作树根路径", onClick: () => navigator.clipboard.writeText(w.path) },
                        ]
                      : [{ label: "复制路径", onClick: () => navigator.clipboard.writeText(w.path) }]),
                  { separator: true },
                  closeTermsItem(scope, w.branch ?? baseName(w.path)),
                ])
              }
              title={`${dirTitle}\n仓库：${repo.name}\n${w.branch ?? `detached ${w.shortHead ?? ""}`}${w.lockReason ? `\n锁定：${w.lockReason}` : ""}${w.workspaces.length ? `\n工作区：${w.workspaces.map((x) => x.name).join("、")}` : ""}`}
            >
              <Icon name="branch" size={14} />
              <div className="side-text">
                <div className="ellipsis">{w.branch ?? `@${w.shortHead ?? ""}`}</div>
                <div className="side-sub ellipsis">{subText}</div>
              </div>
              {w.locked && <span className="badge warn">锁定</span>}
              {!w.exists && <span className="badge warn">失效</span>}
              {w.exists && missingDirs.length > 0 && <span className="badge warn" title={`以下工作目录不存在：${missingDirs.join("、")}`}>目录失效</span>}
              {w.workspaces.length > 0 && <span className="wt-mark" title={`属于工作区「${w.workspaces.map((x) => x.name).join("」「")}」`}>WS</span>}
              <TermBadge scope={scope} />
              <UnreadBadge n={unreadIn(sessions, "worktree", w.path)} />
              {isRunning(w.path) && <span className="pulse" title="有会话正在运行" />}
              <PinButton pinned={p} onToggle={() => togglePin(scope)} />
            </div>
          </Fragment>
        );
      })}
      {all.length === 0 && (
        <div className="side-empty">
          {filterRepo ? `${filterRepo.name} 还没有其他工作树` : "在仓库上新建工作树，每个工作树都有独立的 AI 会话、文件与终端"}
        </div>
      )}
      {all.length > 0 && shown.length === 0 && <div className="side-empty">没有匹配的工作树</div>}
      {adopting && <AddToWorkspaceDialog wt={adopting.w} onClose={() => setAdopting(null)} onSubmit={(wsId) => adopt(adopting.repo, adopting.w, wsId)} />}
      {editingWorkDir && (
        <WorkDirDialog
          wt={editingWorkDir.w}
          onClose={() => setEditingWorkDir(null)}
          onSubmit={(workDirs) => saveWorkDirs(editingWorkDir.repo, editingWorkDir.w, workDirs)}
        />
      )}
    </div>
  );
}

function wtMatches(w: WorktreeEntry, f: string) {
  return (
    baseName(w.path).toLowerCase().includes(f) ||
    (w.branch ?? "").toLowerCase().includes(f) ||
    (w.workDirs ?? []).some((d) => d.toLowerCase().includes(f))
  );
}
