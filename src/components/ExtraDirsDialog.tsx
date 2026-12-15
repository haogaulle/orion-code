import { useEffect, useMemo, useState } from "react";
import { api } from "../lib/api";
import { workspaceMounts } from "../lib/files";
import { findWorktree, linkedWorktrees, useStore } from "../lib/store";
import type { Repo, Scope, SessionMeta, Workspace, WorktreeEntry } from "../lib/types";
import { baseName, effectiveWorkDir, errMsg, formatWorkDirsSummary, samePath } from "../lib/util";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

export function sameScope(a: Scope, b: Scope): boolean {
  if (a.kind !== b.kind) return false;
  return a.kind === "worktree" ? samePath(a.id, b.id) : a.id === b.id;
}

export interface ExtraScopeView {
  icon: "repo" | "branch" | "workspace";
  label: string;
  sub?: string;
  title: string;
  missing: boolean;
}

export function describeExtraScope(
  scope: Scope,
  repos: Repo[],
  workspaces: Workspace[],
  worktrees: Record<string, WorktreeEntry[]>,
): ExtraScopeView {
  if (scope.kind === "repo") {
    const r = repos.find((x) => x.id === scope.id);
    if (!r) return { icon: "repo", label: scope.id, title: "原仓库已移除", missing: true };
    return { icon: "repo", label: r.name, title: `仓库：${r.name}\n${r.path}`, missing: false };
  }
  if (scope.kind === "workspace") {
    const w = workspaces.find((x) => x.id === scope.id);
    if (!w) return { icon: "workspace", label: scope.id, title: "原工作区已移除", missing: true };
    const mounts = workspaceMounts(w);
    const lines = mounts.map((m) => `${m.name} (${m.item.branch}): ${m.path}`);
    return {
      icon: "workspace",
      label: w.name,
      sub: mounts.length ? `${mounts.length}` : "空",
      title: `工作区：${w.name}${lines.length ? `\n${lines.join("\n")}` : "\n（空工作区）"}`,
      missing: w.items.length === 0,
    };
  }
  const found = findWorktree(worktrees, scope.id);
  if (found) {
    const repo = repos.find((r) => r.id === found.repoId);
    const branch = found.entry.branch ?? (found.entry.shortHead ? `@${found.entry.shortHead}` : baseName(scope.id));
    const label = repo ? `${repo.name} · ${branch}` : branch;
    const dirs = found.entry.workDirs ?? [];
    const missingSet = new Set(found.entry.missingWorkDirs ?? []);
    const allMissing = dirs.length > 0 && missingSet.size === dirs.length;
    const missing = !found.entry.exists || allMissing;
    const dirLines = dirs.map((d) => `  - ${d}${missingSet.has(d) ? "（不存在）" : ""}: ${effectiveWorkDir(found.entry.path, d)}`);
    const title = dirs.length
      ? `工作树根目录：${found.entry.path}\n工作目录：\n${dirLines.join("\n")}${repo ? `\n仓库：${repo.name}` : ""}\n分支：${branch}${missing ? "\n目录不存在" : ""}`
      : `工作树：${found.entry.path}${repo ? `\n仓库：${repo.name}` : ""}\n分支：${branch}${missing ? "\n目录不存在" : ""}`;
    return {
      icon: "branch",
      label,
      sub: formatWorkDirsSummary(dirs) || undefined,
      title,
      missing,
    };
  }
  return { icon: "branch", label: baseName(scope.id) || scope.id, title: `工作树：${scope.id}`, missing: false };
}

/** Read-only bar below the chat header showing additional working directories bound to this session. */
export function ExtraDirsBar({ scopes }: { scopes: Scope[] }) {
  const repos = useStore((s) => s.repos);
  const workspaces = useStore((s) => s.workspaces);
  const worktrees = useStore((s) => s.worktrees);
  if (scopes.length === 0) return null;
  return (
    <div className="extra-dirs-bar">
      <span className="extra-dirs-label">附加工作目录</span>
      <div className="extra-dirs-pills">
        {scopes.map((sc) => {
          const info = describeExtraScope(sc, repos, workspaces, worktrees);
          return (
            <span key={`${sc.kind}:${sc.id}`} className={`pill extra-dir-pill${info.missing ? " warn" : ""}`} title={info.title}>
              <Icon name={info.icon} size={12} />
              <span className="ellipsis">{info.label}</span>
              {info.sub && <span className="extra-dir-sub">{info.sub}</span>}
              {info.missing && <span className="extra-dir-sub">失效</span>}
            </span>
          );
        })}
      </div>
    </div>
  );
}

interface Candidate {
  key: string;
  scope: Scope;
  icon: "repo" | "branch" | "workspace";
  label: string;
  sub: string;
  title: string;
  searchText: string;
  disabledReason?: string;
}

/** Modal dialog for appending existing repos / worktrees / workspaces to a session (append-only). */
export function AddExtraDirsDialog({
  session,
  onClose,
  onAdded,
}: {
  session: SessionMeta;
  onClose: () => void;
  onAdded: (meta: SessionMeta) => void;
}) {
  const repos = useStore((s) => s.repos);
  const workspaces = useStore((s) => s.workspaces);
  const worktrees = useStore((s) => s.worktrees);
  const loadWorktrees = useStore((s) => s.loadWorktrees);
  const [query, setQuery] = useState("");
  const [picked, setPicked] = useState<Scope[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    loadWorktrees();
  }, [loadWorktrees]);

  const existing = session.extraScopes ?? [];
  const primaryPaths = useMemo(() => {
    if (session.scope.kind === "repo") {
      const r = repos.find((x) => x.id === session.scope.id);
      return r ? [r.path] : [];
    }
    if (session.scope.kind === "worktree") return [session.scope.id];
    const w = workspaces.find((x) => x.id === session.scope.id);
    return w ? w.items.map((i) => i.path) : [];
  }, [session.scope, repos, workspaces]);

  const attachedPaths = useMemo(() => {
    const out: string[] = [];
    for (const sc of existing) {
      if (sc.kind === "repo") {
        const r = repos.find((x) => x.id === sc.id);
        if (r) out.push(r.path);
      } else if (sc.kind === "worktree") {
        out.push(sc.id);
      } else {
        const w = workspaces.find((x) => x.id === sc.id);
        if (w) out.push(...w.items.map((i) => i.path));
      }
    }
    return out;
  }, [existing, repos, workspaces]);

  const inPrimary = (path: string) => primaryPaths.some((p) => samePath(p, path));
  const inAttached = (path: string) => attachedPaths.some((p) => samePath(p, path));
  const isAlreadyAdded = (sc: Scope) => existing.some((e) => sameScope(e, sc));

  const groups = useMemo(() => {
    const q = query.trim().toLowerCase();
    const match = (c: Candidate) => !q || c.searchText.includes(q);

    const wsItems: Candidate[] = workspaces
      .filter((w) => !sameScope(session.scope, { kind: "workspace", id: w.id }))
      .map((w): Candidate => {
        const sc: Scope = { kind: "workspace", id: w.id };
        const mounts = workspaceMounts(w);
        const members = mounts.map((m) => m.name).join(" · ");
        const disabledReason = isAlreadyAdded(sc) ? "已添加" : w.items.length === 0 ? "空工作区" : undefined;
        return {
          key: `workspace:${w.id}`,
          scope: sc,
          icon: "workspace",
          label: w.name,
          sub: members || "空工作区",
          title: mounts.length ? mounts.map((m) => `${m.name} (${m.item.branch}): ${m.path}`).join("\n") : "空工作区",
          searchText: `${w.name} ${members} ${w.items.map((i) => `${i.path} ${(i.workDirs ?? []).join(" ")}`).join(" ")}`.toLowerCase(),
          disabledReason,
        };
      })
      .filter(match);

    const wtItems: Candidate[] = repos
      .flatMap((r) =>
        linkedWorktrees(r, worktrees[r.id]).map((w): Candidate | null => {
          const sc: Scope = { kind: "worktree", id: w.path };
          if (sameScope(session.scope, sc)) return null;
          const branch = w.branch ?? (w.shortHead ? `@${w.shortHead}` : baseName(w.path));
          const dirs = w.workDirs ?? [];
          const missingSet = new Set(w.missingWorkDirs ?? []);
          const allMissing = dirs.length > 0 && missingSet.size === dirs.length;
          const partialMissing = missingSet.size > 0 && !allMissing;
          const summary = formatWorkDirsSummary(dirs);
          const disabledReason = isAlreadyAdded(sc)
            ? "已添加"
            : !w.exists
              ? "目录不存在"
              : allMissing
                ? "工作目录不存在"
                : inPrimary(w.path)
                  ? "已在当前目录"
                  : inAttached(w.path)
                    ? "已包含"
                    : undefined;
          const dirLines = dirs.map((d) => `  - ${d}${missingSet.has(d) ? "（不存在）" : ""}: ${effectiveWorkDir(w.path, d)}`);
          const title = dirs.length
            ? `工作树根目录：${w.path}\n工作目录：\n${dirLines.join("\n")}\n仓库：${r.name}\n分支：${branch}`
            : `${w.path}\n仓库：${r.name}\n分支：${branch}`;
          return {
            key: `worktree:${w.path}`,
            scope: sc,
            icon: "branch",
            label: branch,
            sub: summary ? `${r.name} · ${summary}${partialMissing ? "（部分缺失）" : ""}` : `${r.name} · ${baseName(w.path)}`,
            title,
            searchText: `${branch} ${r.name} ${baseName(w.path)} ${dirs.join(" ")} ${w.path}`.toLowerCase(),
            disabledReason,
          };
        }),
      )
      .filter((x): x is Candidate => x !== null)
      .filter(match);

    const repoItems: Candidate[] = repos
      .filter((r) => !sameScope(session.scope, { kind: "repo", id: r.id }))
      .map((r): Candidate => {
        const sc: Scope = { kind: "repo", id: r.id };
        const disabledReason = isAlreadyAdded(sc)
          ? "已添加"
          : inPrimary(r.path)
            ? "已在当前目录"
            : inAttached(r.path)
              ? "已包含"
              : undefined;
        return {
          key: `repo:${r.id}`,
          scope: sc,
          icon: "repo",
          label: r.name,
          sub: r.path,
          title: r.path,
          searchText: `${r.name} ${r.path}`.toLowerCase(),
          disabledReason,
        };
      })
      .filter(match);

    return [
      { title: "工作区", items: wsItems },
      { title: "工作树", items: wtItems },
      { title: "仓库", items: repoItems },
    ].filter((g) => g.items.length > 0);
  }, [query, repos, workspaces, worktrees, session.scope, existing, primaryPaths, attachedPaths]);

  const isPicked = (sc: Scope) => picked.some((x) => sameScope(x, sc));
  const toggle = (sc: Scope) =>
    setPicked((prev) => (prev.some((x) => sameScope(x, sc)) ? prev.filter((x) => !sameScope(x, sc)) : [...prev, sc]));

  const submit = async () => {
    if (picked.length === 0) return;
    setBusy(true);
    setError("");
    try {
      const meta = await api.sessionAddExtraScopes(session.id, picked);
      useStore.getState().upsertSession(meta);
      onAdded(meta);
      useStore.getState().toast(`已添加 ${picked.length} 个工作目录到当前会话`, "success");
      onClose();
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title="添加工作目录"
      width={560}
      onClose={() => !busy && onClose()}
      footer={
        <>
          <span className="muted small grow">添加后将持续作用于本会话，不可移除</span>
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || picked.length === 0} onClick={submit}>
            {busy ? "添加中…" : picked.length > 0 ? `添加 (${picked.length})` : "添加"}
          </button>
        </>
      }
    >
      <div className="extra-picker-search">
        <Icon name="search" size={14} />
        <input
          className="input"
          autoFocus
          placeholder="搜索工作区 / 工作树 / 仓库"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      </div>

      <div className="extra-picker-list">
        {groups.length === 0 ? (
          <div className="empty">{query.trim() ? "没有匹配的仓库、工作树或工作区" : "没有其他可添加的仓库、工作树或工作区"}</div>
        ) : (
          groups.map((g) => (
            <div key={g.title} className="extra-picker-group">
              <div className="extra-picker-head">{g.title}</div>
              {g.items.map((c) => {
                const disabled = !!c.disabledReason;
                const checked = c.disabledReason === "已添加" || isPicked(c.scope);
                return (
                  <label
                    key={c.key}
                    className={`extra-picker-item${checked ? " on" : ""}${disabled ? " disabled" : ""}`}
                    title={c.title}
                  >
                    <input
                      type="checkbox"
                      checked={checked}
                      disabled={disabled || busy}
                      onChange={() => !disabled && toggle(c.scope)}
                    />
                    <Icon name={c.icon} size={14} />
                    <span className="extra-picker-text">
                      <span className="ellipsis">{c.label}</span>
                      <span className="extra-picker-sub ellipsis">{c.sub}</span>
                    </span>
                    {c.disabledReason && <span className="badge">{c.disabledReason}</span>}
                  </label>
                );
              })}
            </div>
          ))
        )}
      </div>

      {error && <div className="error-box pre-wrap" style={{ marginTop: 10 }}>{error}</div>}
    </Modal>
  );
}
