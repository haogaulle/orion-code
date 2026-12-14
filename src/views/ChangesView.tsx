import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { scopeKey, useStore } from "../lib/store";
import { relOf, scopeRoot, useFiles } from "../lib/files";
import { usePreview } from "../lib/preview";
import type { Scope } from "../lib/types";
import { errMsg, STATUS_LETTER, baseName } from "../lib/util";
import { DiffView } from "../components/DiffView";
import { openMenu } from "../components/ContextMenu";
import { Icon } from "../components/Icon";
import { Loading, ProgressBar } from "../components/Loading";
import { commitRepo, conflictsFirst, discardFiles, useScopeChanges } from "./ChangesPanel";
import { conflictMenu, conflictTitle, OpBar } from "../components/OpBar";

/** Full-page working-tree changes with inline diff, for a repo or workspace. */
export function ChangesView({ scope }: { scope: Scope }) {
  const { changes, loading, reload } = useScopeChanges(scope);
  const [sel, setSel] = useState<{ repo: string; file: string } | null>(null);
  const [diff, setDiff] = useState<string | null>(null);
  const [err, setErr] = useState("");

  useEffect(() => {
    if (!sel) return;
    setDiff(null);
    setErr("");
    api.gitFileDiff(sel.repo, sel.file).then(setDiff).catch((e) => setErr(errMsg(e)));
  }, [sel, changes]);

  /** Open a changed file in the Files tab of this repository / workspace (or preview when outside custom workDir). */
  const openFile = (abs: string) => {
    const root = scopeRoot(scope);
    const rel = root ? relOf(root, abs) : null;
    if (root && rel) useFiles.getState().openFile(scopeKey(scope), root, rel, { pin: true, show: true });
    else usePreview.getState().open(scopeKey(scope), { path: abs });
  };

  const after = () => {
    reload();
    useStore.getState().bumpGit();
  };

  return (
    <div className="changes-view">
      <div className="changes-list">
        <div className="panel-tabs">
          <span className="grow">工作区改动</span>
          <button className={`icon-btn ${loading ? "spinning" : ""}`} title="刷新" onClick={reload}><Icon name="refresh" size={13} /></button>
        </div>
        <ProgressBar active={loading && changes !== null} />
        <div className="panel-body">
          {changes === null && <Loading />}
          {changes?.map((repo) => (
            <div key={repo.path} className="repo-group">
              <div className="repo-group-head">
                <Icon name="repo" size={12} /> {repo.name} <span className="muted">{repo.branch}</span>
                <div className="grow" />
                {repo.files.length > 0 && !repo.op && (
                  <>
                    <button className="btn xs" onClick={() => discardFiles(repo.path, repo.files.map((f) => f.path), after)}>全部放弃</button>
                    <button className="btn xs primary" onClick={() => commitRepo(repo, after)}>提交</button>
                  </>
                )}
              </div>
              {repo.error && <div className="error-box small">{repo.error}</div>}
              {repo.op && <OpBar repoPath={repo.path} op={repo.op} files={repo.files} after={after} />}
              {conflictsFirst(repo.files).map((f) => (
                <div
                  key={f.path}
                  className={`file-row ${sel?.repo === repo.path && sel.file === f.path ? "sel" : ""}`}
                  title={f.status === "conflicted" ? `${f.path}\n${conflictTitle(f)}` : f.path}
                  onClick={() => setSel({ repo: repo.path, file: f.path })}
                  onDoubleClick={() => f.status !== "deleted" && openFile(f.abs)}
                  onContextMenu={(e) =>
                    openMenu(e, [
                      ...conflictMenu(repo.path, f, repo.op, after),
                      { label: "打开文件", disabled: f.status === "deleted", onClick: () => openFile(f.abs) },
                      ...(repo.op ? [] : [{ label: "提交此文件…", onClick: () => commitRepo(repo, after, [f.path]) }]),
                      { separator: true },
                      { label: "放弃修改", danger: true, onClick: () => discardFiles(repo.path, [f.path], after) },
                    ])
                  }
                >
                  <span className={`st st-${f.status}`}>{STATUS_LETTER[f.status]}</span>
                  <span className="file-name ellipsis">{baseName(f.path)}</span>
                  <span className="file-dir ellipsis">{f.path.includes("/") ? f.path.slice(0, f.path.lastIndexOf("/")) : ""}</span>
                  {f.markers && <span className="badge warn" title={conflictTitle(f)}>未解决</span>}
                  <span className="file-stat">
                    {f.additions > 0 && <span className="add">+{f.additions}</span>}
                    {f.deletions > 0 && <span className="del">-{f.deletions}</span>}
                  </span>
                </div>
              ))}
              {!repo.error && repo.files.length === 0 && <div className="muted small pad">工作区干净</div>}
            </div>
          ))}
        </div>
      </div>
      <div className="changes-diff">
        {!sel ? <div className="empty">选择文件查看差异</div> : err ? <div className="error-box">{err}</div> : diff === null ? <Loading text="加载差异" /> : (
          <>
            <div className="diff-title mono">{sel.file}</div>
            <DiffView diff={diff} />
          </>
        )}
      </div>
    </div>
  );
}
