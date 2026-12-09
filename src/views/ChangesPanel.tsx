import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import type { ChangedFile, RepoChanges, RepoOp, Scope, SessionMeta } from "../lib/types";
import { baseName, normPath, relTo, STATUS_LETTER } from "../lib/util";
import { openMenu } from "../components/ContextMenu";
import { confirmOk } from "../components/Dialogs";
import { commitMessageDialog } from "../components/CommitDialog";
import { showDiff } from "../components/DiffModal";
import { Icon } from "../components/Icon";
import { Loading } from "../components/Loading";
import { conflictMenu, conflictTitle, OpBar } from "../components/OpBar";

/** Conflicted files first, the rest in git's order. */
export const conflictsFirst = (files: ChangedFile[]) => [...files.filter((f) => f.status === "conflicted"), ...files.filter((f) => f.status !== "conflicted")];

export function useScopeChanges(scope: Scope, pollWhile = false, sessionId?: string, extraKey = "") {
  const gitTick = useStore((s) => s.gitTick);
  const [changes, setChanges] = useState<RepoChanges[] | null>(null);
  const [loading, setLoading] = useState(false);
  const seq = useRef(0);
  const load = useCallback(() => {
    const id = ++seq.current;
    setLoading(true);
    api
      .scopeChanges(scope, sessionId)
      .then((c) => id === seq.current && setChanges(c))
      .catch(() => id === seq.current && setChanges([]))
      .finally(() => id === seq.current && setLoading(false));
  }, [scope.kind, scope.id, sessionId, extraKey]); // eslint-disable-line react-hooks/exhaustive-deps
  // A different scope's list must not be shown while the new one loads.
  useEffect(() => setChanges(null), [scope.kind, scope.id]);
  useEffect(load, [load, gitTick]);
  useEffect(() => {
    if (!pollWhile) return;
    const t = setInterval(load, 3000);
    return () => clearInterval(t);
  }, [pollWhile, load]);
  useEffect(() => {
    const onFocus = () => load();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [load]);
  return { changes, loading, reload: load };
}

/** Ask for a message and the files to include, then commit. `only`: files ticked at first (all when omitted). */
export async function commitRepo(repo: RepoChanges, after: () => void, only?: string[]) {
  const res = await commitMessageDialog(repo, only);
  if (!res) return;
  const { message, files } = res;
  const action = files ? { op: "commit" as const, message, files } : { op: "commitAll" as const, message };
  if ((await run(() => api.gitAction(repo.path, action), "已提交")) !== undefined) after();
}

export async function discardFiles(repoPath: string, files: string[], after: () => void) {
  if (!(await confirmOk({ title: "放弃修改", message: `将还原 ${files.length === 1 ? files[0] : `${files.length} 个文件`} 的所有修改（未跟踪文件会被删除），无法撤销。`, danger: true, okText: "放弃修改" }))) return;
  if ((await run(() => api.gitAction(repoPath, { op: "discard", files }), "已放弃修改")) !== undefined) after();
}

export function FileRow({ f, repoPath, onChanged, dim, op }: { f: ChangedFile; repoPath: string; onChanged: () => void; dim?: boolean; op?: RepoOp | null }) {
  const dir = f.path.includes("/") ? f.path.slice(0, f.path.lastIndexOf("/")) : "";
  const openers = useStore((s) => s.settings?.openers ?? []);
  return (
    <div
      className={`file-row ${dim ? "dim" : ""}`}
      title={f.status === "conflicted" ? `${f.path}\n${conflictTitle(f)}` : f.path}
      onClick={() => showDiff(repoPath, f.path)}
      onContextMenu={(e) =>
        openMenu(e, [
          ...(dim ? [] : conflictMenu(repoPath, f, op, onChanged)),
          { label: "查看差异", onClick: () => showDiff(repoPath, f.path) },
          ...openers.filter((o) => o.id === "vscode").map((o) => ({ label: `用 ${o.name} 打开`, onClick: () => run(() => api.openPath(f.abs, o.id)) })),
          { separator: true },
          { label: "放弃修改", danger: true, disabled: dim, onClick: () => discardFiles(repoPath, [f.path], onChanged) },
        ])
      }
    >
      <span className={`st st-${f.status}`}>{STATUS_LETTER[f.status] ?? "?"}</span>
      <span className="file-name ellipsis">{baseName(f.path)}</span>
      <span className="file-dir ellipsis">{dir}</span>
      {!dim && f.markers && <span className="badge warn" title={conflictTitle(f)}>未解决</span>}
      {!dim && (
        <span className="file-stat">
          {f.additions > 0 && <span className="add">+{f.additions}</span>}
          {f.deletions > 0 && <span className="del">-{f.deletions}</span>}
        </span>
      )}
    </div>
  );
}

export function ChangesPanel({ scope, session }: { scope: Scope; session?: SessionMeta }) {
  const [tab, setTab] = useState<"session" | "all">("session");
  const running = session?.status === "running";
  const extraKey = (session?.extraScopes ?? []).map((s) => `${s.kind}:${s.id}`).join("|");
  const { changes, loading, reload } = useScopeChanges(scope, running, session?.id, extraKey);

  useEffect(() => {
    reload();
  }, [session?.files.length, session?.status, reload]);

  // Session-touched files grouped by repo, joined with live git status.
  const sessionGroups = useMemo(() => {
    if (!session || !changes) return [];
    const groups = new Map<string, { repo: RepoChanges; files: { f: ChangedFile; live: boolean }[] }>();
    const sorted = [...changes].sort((a, b) => b.path.length - a.path.length);
    for (const t of session.files) {
      const repo = sorted.find((r) => relTo(r.path, t.path) !== null);
      if (!repo) continue;
      const rel = relTo(repo.path, t.path)!;
      const live = repo.files.find((f) => normPath(f.path) === rel);
      const f: ChangedFile = live ?? { path: rel, abs: t.path, status: t.kind === "delete" ? "deleted" : "modified", staged: false, additions: 0, deletions: 0 };
      if (!groups.has(repo.path)) groups.set(repo.path, { repo, files: [] });
      groups.get(repo.path)!.files.push({ f, live: !!live });
    }
    return [...groups.values()];
  }, [session, changes]);

  const after = () => {
    reload();
    useStore.getState().bumpGit();
  };
  const total = changes?.reduce((n, r) => n + r.files.length, 0) ?? 0;
  const inOp = changes?.some((r) => r.op) ?? false;
  const sessionCount = session?.files.length ?? 0;

  return (
    <aside className="changes-panel">
      <div className="panel-tabs">
        <button className={tab === "session" ? "on" : ""} onClick={() => setTab("session")}>本会话 <span className="count">{sessionCount}</span></button>
        <button className={tab === "all" ? "on" : ""} onClick={() => setTab("all")}>全部改动 <span className={`count ${inOp ? "warn" : ""}`}>{total}</span></button>
        <div className="grow" />
        <button className={`icon-btn ${loading && !running ? "spinning" : ""}`} title="刷新" onClick={reload}><Icon name="refresh" size={13} /></button>
      </div>
      <div className="panel-body">
        {changes === null && <Loading />}
        {changes && tab === "session" && (
          <>
            {!session && <div className="empty">选择一个会话</div>}
            {session && sessionCount === 0 && <div className="empty">该会话还没有修改文件</div>}
            {changes.filter((r) => r.op && !sessionGroups.some((g) => g.repo.path === r.path)).map((repo) => (
              <div key={repo.path} className="repo-group">
                {(changes.length > 1 || scope.kind === "workspace" || repo.extra) && (
                  <div className="repo-group-head">
                    <Icon name="repo" size={12} /> {repo.name} <span className="muted">{repo.branch}</span>
                    {repo.extra && <span className="badge">附加</span>}
                  </div>
                )}
                <OpBar repoPath={repo.path} op={repo.op!} files={repo.files} after={after} session={session} />
                {repo.files.filter((f) => f.status === "conflicted").map((f) => <FileRow key={f.path} f={f} repoPath={repo.path} onChanged={after} op={repo.op} />)}
              </div>
            ))}
            {sessionGroups.map(({ repo, files }) => (
              <div key={repo.path} className="repo-group">
                {(changes.length > 1 || scope.kind === "workspace" || repo.extra) && (
                  <div className="repo-group-head">
                    <Icon name="repo" size={12} /> {repo.name} <span className="muted">{repo.branch}</span>
                    {repo.extra && <span className="badge">附加</span>}
                  </div>
                )}
                {repo.op && <OpBar repoPath={repo.path} op={repo.op} files={repo.files} after={after} session={session} />}
                {files.map(({ f, live }) => <FileRow key={f.path} f={f} repoPath={repo.path} onChanged={after} dim={!live} op={repo.op} />)}
              </div>
            ))}
            {session && sessionCount > 0 && (
              <div className="panel-foot">
                <span className="muted small">灰色表示已提交或已还原</span>
                <div className="grow" />
                <button className="btn sm ghost" onClick={async () => { const m = await run(() => api.sessionClearFiles(session.id)); if (m) useStore.getState().upsertSession(m); }}>清空列表</button>
              </div>
            )}
          </>
        )}
        {changes && tab === "all" && (
          <>
            {changes.map((repo) => (
              <div key={repo.path} className="repo-group">
                <div className="repo-group-head">
                  <Icon name="repo" size={12} /> {repo.name} <span className="muted">{repo.branch}</span>
                  {repo.extra && <span className="badge">附加</span>}
                  <div className="grow" />
                  {repo.files.length > 0 && !repo.op && (
                    <button className="btn xs" onClick={() => commitRepo(repo, after)}>提交</button>
                  )}
                </div>
                {repo.error && <div className="error-box small">{repo.error}</div>}
                {repo.op && <OpBar repoPath={repo.path} op={repo.op} files={repo.files} after={after} session={session} />}
                {conflictsFirst(repo.files).map((f) => <FileRow key={f.path} f={f} repoPath={repo.path} onChanged={after} op={repo.op} />)}
                {!repo.error && repo.files.length === 0 && <div className="muted small pad">工作区干净</div>}
              </div>
            ))}
          </>
        )}
      </div>
    </aside>
  );
}
