import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { BranchInfo, BranchList, Commit, CommitDetail, GitAction, LogResult, RepoOverview, WorktreeAction, WorktreeEntry } from "../lib/types";
import { baseName, errMsg, fmtDate, samePath, STATUS_LETTER } from "../lib/util";
import { MenuItem, openMenu } from "../components/ContextMenu";
import { confirmDialog, confirmOk, promptDialog } from "../components/Dialogs";
import { showDiff } from "../components/DiffModal";
import { Icon } from "../components/Icon";
import { Loading, ProgressBar, SkeletonRows } from "../components/Loading";
import { AddToWorkspaceDialog, AddWorktreeDialog, WorktreePreset } from "../components/WorktreeDialogs";
import { CommitGraph, CommitGraphHandle } from "./CommitGraph";
import { abortOp, continueOp, OP_NAME, skipOp, useRepoOp } from "../components/OpBar";

const PAGE = 1500;

type SideData = { path: string; branches: BranchList; overview: RepoOverview; worktrees: WorktreeEntry[] };
/** `key` identifies path + filters the log was loaded for. */
type LogData = { key: string; limit: number; data: LogResult };

/** Progress text shown while a git action runs. */
const OP_LABEL: Partial<Record<GitAction["op"], string>> = {
  checkout: "切换分支中",
  checkoutRemote: "检出中",
  checkoutCommit: "检出中",
  createBranch: "创建分支中",
  renameBranch: "重命名中",
  deleteBranch: "删除分支中",
  deleteRemoteBranch: "删除中",
  createTag: "创建标签中",
  deleteTag: "删除标签中",
  merge: "合并中",
  rebase: "变基中",
  cherryPick: "Cherry-pick 中",
  revert: "回滚中",
  reset: "重置中",
  push: "推送中",
  pull: "拉取中",
  fetch: "抓取中",
  stash: "暂存中",
  stashPop: "恢复暂存中",
  abortMerge: "中止合并中",
  abortRebase: "中止变基中",
};

/** Actions that can stop on conflicts and leave an operation to continue. */
const CAN_CONFLICT = new Set<GitAction["op"]>(["merge", "rebase", "cherryPick", "revert", "pull"]);

/**
 * Branches, history and worktrees of a repository. `path` is the worktree shown
 * first; the 工作树 group switches the view to any other worktree of the repo.
 */
export function BranchesView({ path: initialPath }: { path: string }) {
  const [path, setPath] = useState(initialPath);
  useEffect(() => setPath(initialPath), [initialPath]);
  const gitTick = useStore((s) => s.gitTick);
  const bumpGit = useStore((s) => s.bumpGit);
  const [side, setSide] = useState<SideData | null>(null);
  const [sideLoading, setSideLoading] = useState(false);
  const [logData, setLogData] = useState<LogData | null>(null);
  const [logLoading, setLogLoading] = useState(false);
  const [limit, setLimit] = useState(PAGE);
  const [onlyCurrent, setOnlyCurrent] = useState(false);
  const [search, setSearch] = useState("");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<Commit | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [branchFilter, setBranchFilter] = useState("");
  // Remote and tag groups start collapsed; the expanded set ("remote:<name>", "tags") is remembered across sessions.
  const [openGroups, setOpenGroups] = useState<Set<string>>(() => {
    try {
      return new Set(JSON.parse(localStorage.getItem("branches.openGroups") ?? "[]"));
    } catch {
      return new Set();
    }
  });
  const groupOpen = (k: string) => !!branchFilter || openGroups.has(k);
  const toggleGroup = (k: string) => {
    const next = new Set(openGroups);
    if (next.has(k)) next.delete(k);
    else next.add(k);
    setOpenGroups(next);
    try {
      localStorage.setItem("branches.openGroups", JSON.stringify([...next]));
    } catch {
      /* ignore */
    }
  };
  const [wtDialog, setWtDialog] = useState<WorktreePreset | null>(null);
  const [adopting, setAdopting] = useState<WorktreeEntry | null>(null);
  const openers = useStore((s) => s.settings?.openers ?? []);
  const selection = useStore((s) => s.selection);
  const graph = useRef<CommitGraphHandle>(null);
  const loadingMore = useRef(false);
  const busyRef = useRef(false);
  const sideSeq = useRef(0);
  const logSeq = useRef(0);

  useEffect(() => {
    setSelected(null);
    setLimit(PAGE);
  }, [path]);

  // Branches/overview/worktrees are cheap; the log can take seconds on a big
  // repo. Load them separately so the sidebar shows up without waiting for the
  // graph, and drop responses that a newer request (e.g. another worktree) has
  // superseded.
  useEffect(() => {
    const id = ++sideSeq.current;
    setSideLoading(true);
    Promise.all([api.gitBranches(path), api.repoOverview(path), api.worktreeList(path).catch(() => [] as WorktreeEntry[])])
      .then(([branches, overview, worktrees]) => {
        if (id === sideSeq.current) setSide({ path, branches, overview, worktrees });
      })
      .catch((e) => id === sideSeq.current && useStore.getState().toast(errMsg(e), "error"))
      .finally(() => id === sideSeq.current && setSideLoading(false));
  }, [path, gitTick]);

  const logKey = `${path}\n${onlyCurrent}\n${query}`;
  useEffect(() => {
    const id = ++logSeq.current;
    setLogLoading(true);
    api
      .gitLog(path, limit, onlyCurrent ? "HEAD" : null, query || null)
      .then((data) => {
        if (id === logSeq.current) setLogData({ key: logKey, limit, data });
      })
      .catch((e) => id === logSeq.current && useStore.getState().toast(errMsg(e), "error"))
      .finally(() => {
        if (id !== logSeq.current) return;
        setLogLoading(false);
        loadingMore.current = false;
      });
  }, [path, limit, onlyCurrent, query, logKey, gitTick]);

  // Data belonging to another worktree is never shown: its menus would act on
  // the wrong checkout. The worktree list is per repository, so it is kept.
  const branches = side?.path === path ? side.branches : null;
  const overview = side?.path === path ? side.overview : null;
  const [repoOp, reloadOp] = useRepoOp(path, overview?.state);
  const worktrees = side?.worktrees ?? [];
  const repoId = worktrees.find((w) => w.repoId)?.repoId;
  const sourceRepo = useStore((s) => s.repos.find((r) => r.id === repoId));
  const logSamePath = !!logData && logData.key.startsWith(`${path}\n`);
  const log = logSamePath ? logData!.data : null;
  const logFresh = logData?.key === logKey;
  /** Filter (全部/当前分支, search) changed: old rows stay, dimmed. */
  const logStale = logLoading && !!log && !logFresh;
  const loadingMoreNow = logLoading && logFresh && limit > logData!.limit;
  const switching = !branches || !log;

  const act = async (action: GitAction, ok: string, label?: string) => {
    if (busyRef.current) {
      useStore.getState().toast(`请等待「${busy}」完成`, "info");
      return false;
    }
    busyRef.current = true;
    setBusy(label ?? OP_LABEL[action.op] ?? "处理中");
    let r: string | undefined;
    try {
      r = await api.gitAction(path, action);
      useStore.getState().toast(ok, "success");
    } catch (e) {
      // Stopped on conflicts: point at where to resolve them instead of git's raw output.
      const op = CAN_CONFLICT.has(action.op) ? await api.gitOpState(path).catch(() => null) : null;
      if (op && op.conflicts > 0) {
        useStore.getState().toast(`${OP_NAME[op.kind]}出现 ${op.conflicts} 个冲突：请在「改动」或会话的改动面板中解决，然后点「继续${OP_NAME[op.kind]}」`, "info");
      } else {
        useStore.getState().toast(errMsg(e), "error");
      }
    }
    busyRef.current = false;
    setBusy(null);
    bumpGit();
    return r !== undefined;
  };

  const current = branches?.current ?? null;
  const mainPath = worktrees[0]?.path ?? initialPath;
  const viewing = worktrees.find((w) => samePath(w.path, path));

  // ---------- worktrees ----------

  const view = (p: string) => {
    setSelected(null);
    setPath(p);
  };

  const wtAct = async (action: WorktreeAction, label = "处理中") => {
    if (busyRef.current) {
      useStore.getState().toast(`请等待「${busy}」完成`, "info");
      return;
    }
    busyRef.current = true;
    setBusy(label);
    const r = await run(() => api.worktreeAction(path, action));
    busyRef.current = false;
    setBusy(null);
    if (r) {
      useStore.getState().toast(r.message, r.message.includes("未删除") ? "info" : "success");
      const target = "path" in action ? action.path : null;
      if (target && samePath(target, path)) {
        // The worktree being viewed was moved away or deleted.
        if (r.path) view(r.path);
        else if (action.op === "remove") view(mainPath);
      }
      if (action.op === "remove" || action.op === "addToWorkspace" || action.op === "move") await useStore.getState().refresh();
      // Keep the sidebar's worktree selection on the worktree that moved, or leave it when deleted.
      const sel = useStore.getState().selection;
      if (target && sel?.kind === "worktree" && samePath(sel.id, target)) {
        if (r.path) useStore.getState().select({ kind: "worktree", id: r.path });
        else if (action.op === "remove") useStore.getState().select(repoId ? { kind: "repo", id: repoId } : null);
      }
    }
    bumpGit();
  };

  const wtName = (w: WorktreeEntry) => baseName(w.path);

  const removeWorktree = async (w: WorktreeEntry) => {
    const r = await confirmDialog({
      title: w.exists ? "删除工作树" : "删除失效记录",
      message: `删除工作树「${wtName(w)}」？\n${w.path}\n\n以该工作树为单元的 AI 会话记录也会一并删除。${w.workspaces.length ? `\n\n它属于工作区「${w.workspaces.map((x) => x.name).join("」「")}」，删除后也会从${w.workspaces.length > 1 ? "这些" : "该"}工作区移除。` : ""}`,
      danger: true,
      okText: "删除",
      checkboxes: [
        w.exists && `强制删除（丢弃未提交的改动${w.locked ? "，并忽略锁定" : ""}）`,
        w.branch ? `同时删除分支 ${w.branch}` : false,
      ],
    });
    if (r.ok) wtAct({ op: "remove", path: w.path, force: !w.exists || r.checks[0], deleteBranch: !!w.branch && r.checks[1] }, "删除中");
  };

  const wtMenu = (w: WorktreeEntry): MenuItem[] => {
    const fixed = w.isMain || w.isRepoRoot;
    return [
      { label: "查看此工作树", disabled: !w.exists || samePath(w.path, path), onClick: () => view(w.path) },
      {
        label: "作为独立工作单元打开",
        disabled: !w.exists || !w.repoId || w.isRepoRoot || (selection?.kind === "worktree" && samePath(selection.id, w.path)),
        onClick: () => useStore.getState().select({ kind: "worktree", id: w.path }),
      },
      ...openers.map((o) => ({ label: `用 ${o.name} 打开`, disabled: !w.exists, onClick: () => run(() => api.openPath(w.path, o.id)) })),
      { label: "在文件管理器中打开", disabled: !w.exists, onClick: () => run(() => api.openPath(w.path, "explorer")) },
      { label: "复制路径", onClick: () => navigator.clipboard.writeText(w.path) },
      ...w.workspaces
        .filter((x) => !(selection?.kind === "workspace" && selection.id === x.id))
        .map((x) => ({ label: `前往工作区「${x.name}」`, onClick: () => useStore.getState().select({ kind: "workspace", id: x.id }) })),
      { separator: true },
      w.locked
        ? { label: "解锁", onClick: () => wtAct({ op: "unlock", path: w.path }, "解锁中") }
        : {
            label: "锁定…",
            disabled: w.isMain,
            onClick: async () => {
              const reason = await promptDialog({ title: "锁定工作树", label: "锁定原因（可选）", placeholder: "例如：位于移动硬盘上", allowEmpty: true, okText: "锁定" });
              if (reason !== null) wtAct({ op: "lock", path: w.path, reason }, "锁定中");
            },
          },
      {
        label: "移动…",
        disabled: fixed || !w.exists,
        onClick: async () => {
          const to = await promptDialog({ title: "移动工作树", label: "新目录（绝对路径，必须不存在或为空）", initial: w.path, okText: "移动" });
          if (to && !samePath(to, w.path)) wtAct({ op: "move", path: w.path, newPath: to.trim() }, "移动中");
        },
      },
      { label: "加入工作区…", disabled: !w.exists || !w.repoId, onClick: () => setAdopting(w) },
      { separator: true },
      { label: w.exists ? "删除工作树…" : "删除失效记录", danger: true, disabled: fixed, onClick: () => removeWorktree(w) },
    ];
  };

  const newWorktreeAt = (base: string): MenuItem => ({ label: "基于此新建工作树…", onClick: () => setWtDialog({ branch: "wt/feature", createBranch: true, base }) });

  const newBranch = async (start: string) => {
    const name = await promptDialog({ title: "新建分支", label: `基于 ${start}`, placeholder: "feature/xxx", okText: "创建并检出" });
    if (name) act({ op: "createBranch", name: name.trim(), start, checkout: true }, `已创建并检出 ${name}`);
  };

  const localMenu = (b: BranchInfo): MenuItem[] => [
    { label: "检出", disabled: b.isCurrent || !!b.worktree, onClick: () => act({ op: "checkout", branch: b.name }, `已切换到 ${b.name}`) },
    { label: "基于此新建分支…", onClick: () => newBranch(b.name) },
    b.worktree
      ? { label: `切换到所在工作树（${baseName(b.worktree)}）`, onClick: () => view(b.worktree!) }
      : { label: "在新工作树中检出…", disabled: b.isCurrent, onClick: () => setWtDialog({ branch: b.name, createBranch: false, base: null }) },
    newWorktreeAt(b.name),
    { separator: true },
    { label: `合并到当前分支（${current ?? "HEAD"}）`, disabled: b.isCurrent, onClick: async () => (await confirmOk({ title: "合并分支", message: `将 ${b.name} 合并到 ${current}？` })) && act({ op: "merge", branch: b.name, noFf: false }, "合并完成") },
    { label: `将当前分支变基到此`, disabled: b.isCurrent, onClick: async () => (await confirmOk({ title: "变基", message: `将 ${current} 变基到 ${b.name}？` })) && act({ op: "rebase", onto: b.name }, "变基完成") },
    { separator: true },
    { label: "推送", onClick: () => act({ op: "push", branch: b.name, setUpstream: !b.upstream, force: false }, `已推送 ${b.name}`, "推送中") },
    { label: "强制推送（--force-with-lease）", onClick: async () => (await confirmOk({ title: "强制推送", message: `强制推送 ${b.name} 会覆盖远程历史。`, danger: true })) && act({ op: "push", branch: b.name, setUpstream: !b.upstream, force: true }, `已强制推送 ${b.name}`, "推送中") },
    { label: "重命名…", onClick: async () => { const n = await promptDialog({ title: "重命名分支", initial: b.name }); if (n && n !== b.name) act({ op: "renameBranch", old: b.name, new: n.trim() }, "已重命名"); } },
    { separator: true },
    {
      label: "删除分支",
      danger: true,
      disabled: b.isCurrent || !!b.worktree,
      onClick: async () => {
        const r = await confirmDialog({ title: "删除分支", message: `删除本地分支 ${b.name}？`, danger: true, okText: "删除", checkbox: "强制删除（未合并也删除）" });
        if (r.ok) act({ op: "deleteBranch", name: b.name, force: r.checked }, `已删除 ${b.name}`);
      },
    },
  ];

  const remoteMenu = (b: BranchInfo): MenuItem[] => {
    const short = b.name.slice((b.remote?.length ?? 0) + 1);
    return [
      {
        label: "检出为本地分支…",
        onClick: async () => {
          const n = await promptDialog({ title: "检出远程分支", label: `跟踪 ${b.name}`, initial: short });
          if (n) act({ op: "checkoutRemote", remoteBranch: b.name, localName: n.trim() }, `已检出 ${n}`);
        },
      },
      { label: "基于此新建分支…", onClick: () => newBranch(b.name) },
      { label: "在新工作树中检出…", onClick: () => setWtDialog({ branch: b.name, createBranch: false, base: null }) },
      newWorktreeAt(b.name),
      { separator: true },
      { label: `合并到当前分支（${current ?? "HEAD"}）`, onClick: async () => (await confirmOk({ title: "合并分支", message: `将 ${b.name} 合并到 ${current}？` })) && act({ op: "merge", branch: b.name, noFf: false }, "合并完成") },
      { separator: true },
      { label: "删除远程分支", danger: true, onClick: async () => (await confirmOk({ title: "删除远程分支", message: `从 ${b.remote} 删除 ${short}？`, danger: true, okText: "删除" })) && act({ op: "deleteRemoteBranch", remote: b.remote!, name: short }, "已删除远程分支", "删除中") },
    ];
  };

  const tagMenu = (b: BranchInfo): MenuItem[] => [
    { label: "检出（分离 HEAD）", onClick: () => act({ op: "checkoutCommit", hash: b.name }, `已检出 ${b.name}`) },
    { label: "基于此新建分支…", onClick: () => newBranch(b.name) },
    newWorktreeAt(b.name),
    { separator: true },
    { label: "删除标签", danger: true, onClick: async () => (await confirmOk({ title: "删除标签", message: `删除本地标签 ${b.name}？`, danger: true })) && act({ op: "deleteTag", name: b.name }, "已删除标签") },
  ];

  const commitMenu = (e: React.MouseEvent, c: Commit) => {
    setSelected(c);
    openMenu(e, [
      { label: "检出此提交（分离 HEAD）", onClick: () => act({ op: "checkoutCommit", hash: c.hash }, `已检出 ${c.short}`) },
      { label: "在此创建分支…", onClick: () => newBranch(c.hash) },
      newWorktreeAt(c.hash),
      {
        label: "创建标签…",
        onClick: async () => {
          const n = await promptDialog({ title: "创建标签", label: `在 ${c.short}`, placeholder: "v1.0.0" });
          if (n) act({ op: "createTag", name: n.trim(), hash: c.hash, message: null }, `已创建标签 ${n}`);
        },
      },
      { separator: true },
      { label: "Cherry-pick 到当前分支", onClick: () => act({ op: "cherryPick", hash: c.hash }, "Cherry-pick 完成") },
      { label: "回滚此提交（revert）", onClick: async () => (await confirmOk({ title: "回滚提交", message: `创建一个新提交来撤销 ${c.short}？` })) && act({ op: "revert", hash: c.hash }, "已回滚") },
      { separator: true },
      { label: "重置当前分支到此（soft）", onClick: () => act({ op: "reset", hash: c.hash, mode: "soft" }, "已重置") },
      { label: "重置当前分支到此（mixed）", onClick: () => act({ op: "reset", hash: c.hash, mode: "mixed" }, "已重置") },
      { label: "重置当前分支到此（hard）", danger: true, onClick: async () => (await confirmOk({ title: "硬重置", message: `丢弃工作区所有改动并重置到 ${c.short}？`, danger: true })) && act({ op: "reset", hash: c.hash, mode: "hard" }, "已重置") },
      { separator: true },
      { label: "复制提交哈希", onClick: () => navigator.clipboard.writeText(c.hash) },
    ]);
  };

  const onNearEnd = useCallback(() => {
    if (log?.hasMore && !loadingMore.current) {
      loadingMore.current = true;
      setLimit((l) => l + PAGE);
    }
  }, [log?.hasMore]);

  const grouped = useMemo(() => {
    const f = branchFilter.toLowerCase();
    const list = (branches?.branches ?? []).filter((b) => b.name.toLowerCase().includes(f));
    const byRemote = new Map<string, BranchInfo[]>();
    for (const b of list.filter((b) => b.kind === "remote")) {
      const r = b.remote ?? "remote";
      byRemote.set(r, [...(byRemote.get(r) ?? []), b]);
    }
    return {
      worktrees: worktrees.filter((w) => baseName(w.path).toLowerCase().includes(f) || (w.branch ?? "").toLowerCase().includes(f)),
      local: list.filter((b) => b.kind === "local"),
      remotes: [...byRemote.entries()],
      tags: list.filter((b) => b.kind === "tag").sort((a, b) => b.date - a.date),
    };
  }, [branches, branchFilter, worktrees]);

  const jump = (b: BranchInfo) => {
    if (!graph.current?.scrollToHash(b.head)) useStore.getState().toast("该提交不在当前加载的历史中", "info");
  };

  const branchRow = (b: BranchInfo, menu: (b: BranchInfo) => MenuItem[]) => (
    <div
      key={b.fullRef}
      className={`branch-row ${b.isCurrent ? "current" : ""}`}
      onClick={() => jump(b)}
      onDoubleClick={() => {
        if (b.kind !== "local" || b.isCurrent) return;
        if (b.worktree) view(b.worktree);
        else act({ op: "checkout", branch: b.name }, `已切换到 ${b.name}`);
      }}
      onContextMenu={(e) => openMenu(e, menu(b))}
      title={`${b.name}\n${b.subject}${b.worktree ? `\n已在工作树中检出: ${b.worktree}` : ""}`}
    >
      <Icon name={b.kind === "tag" ? "tag" : b.kind === "remote" ? "cloud" : "branch"} size={13} />
      <span className="ellipsis grow">{b.kind === "remote" ? b.name.slice((b.remote?.length ?? 0) + 1) : b.name}</span>
      {b.worktree && <span className="wt-mark" title={`已在工作树中检出：${b.worktree}\n双击切换到该工作树`}>WT</span>}
      {b.gone && <span className="badge warn">gone</span>}
      {b.ahead > 0 && <span className="badge">↑{b.ahead}</span>}
      {b.behind > 0 && <span className="badge">↓{b.behind}</span>}
    </div>
  );

  const worktreeRow = (w: WorktreeEntry) => {
    const on = samePath(w.path, path);
    return (
      <div
        key={w.path}
        className={`branch-row wt-row ${on ? "current" : ""} ${w.exists ? "" : "missing"}`}
        onClick={() => w.exists && !on && view(w.path)}
        onContextMenu={(e) => openMenu(e, wtMenu(w))}
        title={`${w.path}\n${w.branch ?? `detached ${w.shortHead ?? ""}`}${w.lockReason ? `\n锁定：${w.lockReason}` : ""}${w.prunableReason ? `\n失效：${w.prunableReason}` : ""}${w.workspaces.length ? `\n工作区：${w.workspaces.map((x) => x.name).join("、")}` : ""}`}
      >
        {on && switching ? <span className="spinner" title="加载中" /> : <Icon name={w.isMain ? "repo" : "folder"} size={13} />}
        <span className="ellipsis wt-name">{wtName(w)}</span>
        <span className="ellipsis grow wt-branch">{w.branch ?? `@${w.shortHead ?? ""}`}</span>
        {w.locked && <span className="badge warn">锁定</span>}
        {!w.exists && <span className="badge warn">失效</span>}
        {w.workspaces.length > 0 && <span className="wt-mark">WS</span>}
      </div>
    );
  };

  return (
    <div className="branches">
      <div className="branch-side">
        <div className="branch-toolbar">
          <button className="btn sm" disabled={!!busy} title="git fetch --all --prune" onClick={() => act({ op: "fetch", prune: true }, "抓取完成", "抓取中")}>
            <Icon name="refresh" size={13} /> 抓取
          </button>
          <button className="btn sm" disabled={!!busy} title="git pull --ff-only" onClick={() => act({ op: "pull", rebase: false }, "拉取完成", "拉取中")}>
            <Icon name="down" size={13} /> 拉取
          </button>
          <button className="btn sm" disabled={!!busy || !current} title="git push" onClick={() => act({ op: "push", branch: null, setUpstream: !overview?.upstream, force: false }, "推送完成", "推送中")}>
            <Icon name="up" size={13} /> 推送
          </button>
          <button
            className="icon-btn"
            title="更多"
            onClick={(e) =>
              openMenu(e, [
                { label: "新建分支…", onClick: () => newBranch("HEAD") },
                { label: "拉取（rebase）", onClick: () => act({ op: "pull", rebase: true }, "拉取完成", "拉取中") },
                { separator: true },
                { label: "暂存改动（stash）", onClick: async () => { const m = await promptDialog({ title: "暂存改动", label: "说明（可选）", initial: "WIP" }); if (m !== null) act({ op: "stash", message: m }, "已暂存"); } },
                { label: "恢复暂存（stash pop）", onClick: () => act({ op: "stashPop" }, "已恢复暂存") },
              ])
            }
          >
            <Icon name="more" size={15} />
          </button>
        </div>
        <ProgressBar active={!!busy || sideLoading} />
        {busy && <div className="busy-line"><span className="spinner" /> {busy}…</div>}
        {overview?.state && (
          <div className="state-banner">
            <span className="grow">
              {repoOp
                ? `正在${OP_NAME[repoOp.kind]}${repoOp.total && repoOp.total > 1 ? `（${repoOp.step ?? "?"}/${repoOp.total}）` : ""}${repoOp.conflicts ? `，${repoOp.conflicts} 个冲突待解决` : "，冲突已解决"}`
                : `正在${overview.state}`}
            </span>
            {repoOp && <button className="btn xs" disabled={!!busy} onClick={() => continueOp(path, repoOp, () => { bumpGit(); reloadOp(); })}>继续</button>}
            {repoOp && repoOp.kind !== "merging" && <button className="btn xs" disabled={!!busy} onClick={() => skipOp(path, repoOp, () => { bumpGit(); reloadOp(); })}>跳过</button>}
            {repoOp && <button className="btn xs" disabled={!!busy} onClick={() => abortOp(path, repoOp, () => { bumpGit(); reloadOp(); })}>中止</button>}
          </div>
        )}
        {viewing && worktrees.length > 1 && (
          <div className="branch-head-info wt-viewing" title={viewing.path}>
            <Icon name={viewing.isMain ? "repo" : "folder"} size={13} /> <span className="ellipsis grow">{wtName(viewing)}</span>
            {!samePath(path, initialPath) && <button className="btn xs" onClick={() => view(initialPath)}>返回</button>}
          </div>
        )}
        <div className="branch-head-info">
          <Icon name="branch" size={13} /> <b>{branches ? current ?? `HEAD (${branches.head ?? "-"})` : "…"}</b>
          {overview?.upstream && <span className="muted"> → {overview.upstream}</span>}
          {!!overview?.ahead && <span className="badge">↑{overview.ahead}</span>}
          {!!overview?.behind && <span className="badge">↓{overview.behind}</span>}
        </div>
        <div className="side-search small">
          <Icon name="search" size={12} />
          <input placeholder="筛选分支" value={branchFilter} onChange={(e) => setBranchFilter(e.target.value)} />
        </div>
        <div className="branch-scroll">
          <div className="branch-group row">
            <span className="grow">工作树 <span className="muted">{worktrees.length}</span></span>
            <button className="icon-btn" title="新建工作树" onClick={() => setWtDialog({ branch: "wt/feature", createBranch: true, base: current ?? "HEAD" })}><Icon name="plus" size={12} /></button>
            <button
              className="icon-btn"
              title="更多"
              onClick={(e) =>
                openMenu(e, [
                  ...(sourceRepo && !(selection?.kind === "repo" && selection.id === sourceRepo.id)
                    ? [{ label: `打开源仓库「${sourceRepo.name}」`, onClick: () => useStore.getState().select({ kind: "repo", id: sourceRepo.id }) }, { separator: true }]
                    : []),
                  { label: "清理失效工作树（prune）", onClick: () => wtAct({ op: "prune" }, "清理中") },
                  { label: "修复工作树链接（repair）", onClick: () => wtAct({ op: "repair" }, "修复中") },
                ])
              }
            >
              <Icon name="more" size={12} />
            </button>
          </div>
          {side ? grouped.worktrees.map(worktreeRow) : <SkeletonRows rows={2} />}
          {!branches && <SkeletonRows rows={side ? 8 : 6} />}
          {branches && <div className="branch-group">本地分支 <span className="muted">{grouped.local.length}</span></div>}
          {grouped.local.map((b) => branchRow(b, localMenu))}
          {grouped.remotes.map(([remote, list]) => (
            <div key={remote}>
              <div className="branch-group row toggle" onClick={() => toggleGroup(`remote:${remote}`)}>
                <Icon name="chevron" size={10} className={`caret ${groupOpen(`remote:${remote}`) ? "open" : ""}`} />
                <span className="grow">远程 · {remote} <span className="muted">{list.length}</span></span>
              </div>
              {groupOpen(`remote:${remote}`) && list.map((b) => branchRow(b, remoteMenu))}
            </div>
          ))}
          {grouped.tags.length > 0 && (
            <>
              <div className="branch-group row toggle" onClick={() => toggleGroup("tags")}>
                <Icon name="chevron" size={10} className={`caret ${groupOpen("tags") ? "open" : ""}`} />
                <span className="grow">标签 <span className="muted">{grouped.tags.length}</span></span>
              </div>
              {groupOpen("tags") && grouped.tags.map((b) => branchRow(b, tagMenu))}
            </>
          )}
        </div>
      </div>

      <div className="history">
        <div className="history-toolbar">
          <div className="seg-tabs sm">
            <button className={!onlyCurrent ? "on" : ""} onClick={() => setOnlyCurrent(false)}>全部分支</button>
            <button className={onlyCurrent ? "on" : ""} onClick={() => setOnlyCurrent(true)}>当前分支</button>
          </div>
          <div className="side-search small" style={{ width: 240 }}>
            <Icon name="search" size={12} />
            <input placeholder="搜索提交信息，回车" value={search} onChange={(e) => setSearch(e.target.value)} onKeyDown={(e) => e.key === "Enter" && setQuery(search)} />
            {query && <button className="icon-btn" onClick={() => { setSearch(""); setQuery(""); }}><Icon name="x" size={12} /></button>}
          </div>
          <div className="grow" />
          <span className="muted small row">
            {logLoading && <span className="spinner" />}
            {log && !logStale ? `${log.commits.length}${log.hasMore ? "+" : ""} 个提交` : "加载中…"}
          </span>
        </div>
        <div className="history-cols">
          <span style={{ flex: 1 }}>图谱 / 提交信息</span>
          <span className="commit-author">作者</span>
          <span className="commit-date">时间</span>
          <span className="commit-hash">提交</span>
        </div>
        <ProgressBar active={logLoading && !loadingMoreNow} />
        {!log && <SkeletonRows rows={18} graph />}
        {log && (
          <div className={`col fill ${logStale ? "stale" : ""}`}>
          <CommitGraph
            ref={graph}
            commits={log.commits}
            lanes={log.lanes}
            head={log.head}
            selected={selected?.hash}
            onSelect={setSelected}
            onMenu={commitMenu}
            onNearEnd={onNearEnd}
          />
          </div>
        )}
        {log && !logStale && log.commits.length === 0 && <div className="empty">没有提交</div>}
        {loadingMoreNow && <div className="load-more"><span className="spinner" /> 加载更多提交…</div>}
      </div>

      {selected && <CommitDetailPane path={path} commit={selected} onClose={() => setSelected(null)} />}
      {wtDialog && (
        <AddWorktreeDialog
          repoPath={path}
          mainPath={mainPath}
          preset={wtDialog}
          onClose={() => setWtDialog(null)}
          onDone={(p) => {
            bumpGit();
            view(p);
          }}
        />
      )}
      {adopting && (
        <AddToWorkspaceDialog wt={adopting} onClose={() => setAdopting(null)} onSubmit={(wsId) => wtAct({ op: "addToWorkspace", path: adopting.path, workspaceId: wsId }, "加入中")} />
      )}
    </div>
  );
}

function CommitDetailPane({ path, commit, onClose }: { path: string; commit: Commit; onClose: () => void }) {
  const [d, setD] = useState<CommitDetail | null>(null);
  const [err, setErr] = useState("");
  useEffect(() => {
    setD(null);
    setErr("");
    api.gitCommitDetail(path, commit.hash).then(setD).catch((e) => setErr(errMsg(e)));
  }, [path, commit.hash]);
  const adds = d?.files.reduce((n, f) => n + (f.additions ?? 0), 0) ?? 0;
  const dels = d?.files.reduce((n, f) => n + (f.deletions ?? 0), 0) ?? 0;
  return (
    <div className="commit-detail">
      <div className="cd-head">
        <span className="mono">{commit.short}</span>
        <button className="icon-btn" title="复制" onClick={() => navigator.clipboard.writeText(commit.hash)}><Icon name="link" size={12} /></button>
        <div className="grow" />
        <button className="icon-btn" onClick={onClose}><Icon name="x" size={14} /></button>
      </div>
      {err && <div className="error-box">{err}</div>}
      {!d && !err && <Loading />}
      {d && (
        <div className="cd-body">
          <div className="cd-msg pre-wrap">{d.message}</div>
          <div className="cd-meta">
            <div><span className="muted">作者</span> {d.author} &lt;{d.email}&gt;</div>
            <div><span className="muted">时间</span> {fmtDate(d.authorTime)}</div>
            {d.committer !== d.author && <div><span className="muted">提交者</span> {d.committer}</div>}
            <div><span className="muted">父提交</span> {d.parents.map((p) => <span key={p} className="mono">{p.slice(0, 8)} </span>)}</div>
          </div>
          <div className="cd-files-head">
            {d.files.length} 个文件 <span className="add">+{adds}</span> <span className="del">-{dels}</span>
          </div>
          {d.files.map((f) => (
            <div key={f.path} className="file-row" title={f.oldPath ? `${f.oldPath} → ${f.path}` : f.path} onClick={() => showDiff(path, f.path, d.hash)}>
              <span className={`st st-${f.status}`}>{STATUS_LETTER[f.status] ?? "M"}</span>
              <span className="file-name ellipsis">{f.path.split("/").pop()}</span>
              <span className="file-dir ellipsis">{f.path.includes("/") ? f.path.slice(0, f.path.lastIndexOf("/")) : ""}</span>
              <span className="file-stat">
                {f.additions != null ? <><span className="add">+{f.additions}</span><span className="del">-{f.deletions}</span></> : <span className="muted">bin</span>}
              </span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
