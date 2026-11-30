import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { BranchInfo, BranchList, Commit, CommitDetail, GitAction, LogResult, RepoOverview } from "../lib/types";
import { errMsg, fmtDate, STATUS_LETTER } from "../lib/util";
import { MenuItem, openMenu } from "../components/ContextMenu";
import { confirmDialog, confirmOk, promptDialog } from "../components/Dialogs";
import { showDiff } from "../components/DiffModal";
import { Icon } from "../components/Icon";
import { CommitGraph, CommitGraphHandle } from "./CommitGraph";

const PAGE = 1500;

export function BranchesView({ path }: { path: string }) {
  const gitTick = useStore((s) => s.gitTick);
  const bumpGit = useStore((s) => s.bumpGit);
  const [branches, setBranches] = useState<BranchList | null>(null);
  const [log, setLog] = useState<LogResult | null>(null);
  const [overview, setOverview] = useState<RepoOverview | null>(null);
  const [limit, setLimit] = useState(PAGE);
  const [onlyCurrent, setOnlyCurrent] = useState(false);
  const [search, setSearch] = useState("");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<Commit | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [branchFilter, setBranchFilter] = useState("");
  const graph = useRef<CommitGraphHandle>(null);
  const loadingMore = useRef(false);

  const reload = useCallback(async () => {
    try {
      const [b, l, o] = await Promise.all([
        api.gitBranches(path),
        api.gitLog(path, limit, onlyCurrent ? "HEAD" : null, query || null),
        api.repoOverview(path),
      ]);
      setBranches(b);
      setLog(l);
      setOverview(o);
    } catch (e) {
      useStore.getState().toast(errMsg(e), "error");
    } finally {
      loadingMore.current = false;
    }
  }, [path, limit, onlyCurrent, query]);

  useEffect(() => {
    reload();
  }, [reload, gitTick]);

  useEffect(() => {
    setSelected(null);
    setLimit(PAGE);
  }, [path]);

  const act = async (action: GitAction, ok: string, label?: string) => {
    setBusy(label ?? ok);
    const r = await run(() => api.gitAction(path, action), ok);
    setBusy(null);
    bumpGit();
    return r !== undefined;
  };

  const current = branches?.current ?? null;

  const newBranch = async (start: string) => {
    const name = await promptDialog({ title: "新建分支", label: `基于 ${start}`, placeholder: "feature/xxx", okText: "创建并检出" });
    if (name) act({ op: "createBranch", name: name.trim(), start, checkout: true }, `已创建并检出 ${name}`);
  };

  const localMenu = (b: BranchInfo): MenuItem[] => [
    { label: "检出", disabled: b.isCurrent || !!b.worktree, onClick: () => act({ op: "checkout", branch: b.name }, `已切换到 ${b.name}`) },
    { label: "基于此新建分支…", onClick: () => newBranch(b.name) },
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
      { label: `合并到当前分支（${current ?? "HEAD"}）`, onClick: async () => (await confirmOk({ title: "合并分支", message: `将 ${b.name} 合并到 ${current}？` })) && act({ op: "merge", branch: b.name, noFf: false }, "合并完成") },
      { separator: true },
      { label: "删除远程分支", danger: true, onClick: async () => (await confirmOk({ title: "删除远程分支", message: `从 ${b.remote} 删除 ${short}？`, danger: true, okText: "删除" })) && act({ op: "deleteRemoteBranch", remote: b.remote!, name: short }, "已删除远程分支", "删除中") },
    ];
  };

  const tagMenu = (b: BranchInfo): MenuItem[] => [
    { label: "检出（分离 HEAD）", onClick: () => act({ op: "checkoutCommit", hash: b.name }, `已检出 ${b.name}`) },
    { label: "基于此新建分支…", onClick: () => newBranch(b.name) },
    { separator: true },
    { label: "删除标签", danger: true, onClick: async () => (await confirmOk({ title: "删除标签", message: `删除本地标签 ${b.name}？`, danger: true })) && act({ op: "deleteTag", name: b.name }, "已删除标签") },
  ];

  const commitMenu = (e: React.MouseEvent, c: Commit) => {
    setSelected(c);
    openMenu(e, [
      { label: "检出此提交（分离 HEAD）", onClick: () => act({ op: "checkoutCommit", hash: c.hash }, `已检出 ${c.short}`) },
      { label: "在此创建分支…", onClick: () => newBranch(c.hash) },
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
      local: list.filter((b) => b.kind === "local"),
      remotes: [...byRemote.entries()],
      tags: list.filter((b) => b.kind === "tag").sort((a, b) => b.date - a.date),
    };
  }, [branches, branchFilter]);

  const jump = (b: BranchInfo) => {
    if (!graph.current?.scrollToHash(b.head)) useStore.getState().toast("该提交不在当前加载的历史中", "info");
  };

  const branchRow = (b: BranchInfo, menu: (b: BranchInfo) => MenuItem[]) => (
    <div
      key={b.fullRef}
      className={`branch-row ${b.isCurrent ? "current" : ""}`}
      onClick={() => jump(b)}
      onDoubleClick={() => b.kind === "local" && !b.isCurrent && !b.worktree && act({ op: "checkout", branch: b.name }, `已切换到 ${b.name}`)}
      onContextMenu={(e) => openMenu(e, menu(b))}
      title={`${b.name}\n${b.subject}${b.worktree ? `\n已在工作树中检出: ${b.worktree}` : ""}`}
    >
      <Icon name={b.kind === "tag" ? "tag" : b.kind === "remote" ? "cloud" : "branch"} size={13} />
      <span className="ellipsis grow">{b.kind === "remote" ? b.name.slice((b.remote?.length ?? 0) + 1) : b.name}</span>
      {b.worktree && <span className="wt-mark" title="已在其他工作树中检出">WT</span>}
      {b.gone && <span className="badge warn">gone</span>}
      {b.ahead > 0 && <span className="badge">↑{b.ahead}</span>}
      {b.behind > 0 && <span className="badge">↓{b.behind}</span>}
    </div>
  );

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
        {busy && <div className="busy-line"><span className="spinner" /> {busy}…</div>}
        {overview?.state && (
          <div className="state-banner">
            正在{overview.state === "merging" ? "合并" : overview.state === "rebasing" ? "变基" : overview.state}，请解决冲突后提交
            {overview.state === "merging" && <button className="btn xs" onClick={() => act({ op: "abortMerge" }, "已中止合并")}>中止</button>}
            {overview.state === "rebasing" && <button className="btn xs" onClick={() => act({ op: "abortRebase" }, "已中止变基")}>中止</button>}
          </div>
        )}
        <div className="branch-head-info">
          <Icon name="branch" size={13} /> <b>{current ?? `HEAD (${branches?.head ?? "-"})`}</b>
          {overview?.upstream && <span className="muted"> → {overview.upstream}</span>}
          {!!overview?.ahead && <span className="badge">↑{overview.ahead}</span>}
          {!!overview?.behind && <span className="badge">↓{overview.behind}</span>}
        </div>
        <div className="side-search small">
          <Icon name="search" size={12} />
          <input placeholder="筛选分支" value={branchFilter} onChange={(e) => setBranchFilter(e.target.value)} />
        </div>
        <div className="branch-scroll">
          <div className="branch-group">本地分支 <span className="muted">{grouped.local.length}</span></div>
          {grouped.local.map((b) => branchRow(b, localMenu))}
          {grouped.remotes.map(([remote, list]) => (
            <div key={remote}>
              <div className="branch-group">远程 · {remote} <span className="muted">{list.length}</span></div>
              {list.map((b) => branchRow(b, remoteMenu))}
            </div>
          ))}
          {grouped.tags.length > 0 && (
            <>
              <div className="branch-group">标签 <span className="muted">{grouped.tags.length}</span></div>
              {grouped.tags.map((b) => branchRow(b, tagMenu))}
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
          <span className="muted small">{log ? `${log.commits.length}${log.hasMore ? "+" : ""} 个提交` : "加载中…"}</span>
        </div>
        <div className="history-cols">
          <span style={{ flex: 1 }}>图谱 / 提交信息</span>
          <span className="commit-author">作者</span>
          <span className="commit-date">时间</span>
          <span className="commit-hash">提交</span>
        </div>
        {log && (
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
        )}
        {log && log.commits.length === 0 && <div className="empty">没有提交</div>}
      </div>

      {selected && <CommitDetailPane path={path} commit={selected} onClose={() => setSelected(null)} />}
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
