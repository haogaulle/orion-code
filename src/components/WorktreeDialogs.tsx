import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api } from "../lib/api";
import { scopeKey, useStore } from "../lib/store";
import { dirtyCount, useFiles } from "../lib/files";
import type { FsEntry, ItemSpec, WorktreeEntry } from "../lib/types";
import { baseName, cleanRelWorkDir, effectiveWorkDir, errMsg, normPath, primaryWorkDir, relTo, samePath } from "../lib/util";
import { BranchPicker } from "./BranchPicker";
import { confirmOk } from "./Dialogs";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

export function parentDir(p: string) {
  const n = normPath(p);
  const i = n.lastIndexOf("/");
  return i > 0 ? n.slice(0, i) : n;
}

export const slugify = (s: string) => s.replace(/[^\w.\-一-龥]+/g, "-").replace(/^-+|-+$/g, "") || "worktree";

export type WorktreePreset = Pick<ItemSpec, "branch" | "createBranch" | "base">;

const isWin = navigator.userAgent.includes("Windows");
const relKey = (r: string) => (isWin ? r.toLowerCase() : r);
const sameRel = (a: string, b: string) => relKey(a) === relKey(b);
const isUnderRel = (child: string, ancestor: string) => relKey(child).startsWith(relKey(ancestor) + "/");

function looksAbsolute(raw: string): boolean {
  const t = raw.trim();
  return t.startsWith("/") || t.startsWith("\\") || /^[a-z]:/i.test(t);
}

function resolveSingleWorkDir(basePath: string, raw: string): { ok: true; rel: string } | { ok: false; error: string } {
  const t = raw.trim();
  if (!t) return { ok: true, rel: "" };
  if (looksAbsolute(t)) {
    const rel = relTo(basePath, t);
    if (rel === null) return { ok: false, error: `所选目录必须位于基准目录内：${normPath(basePath)}` };
    const clean = cleanRelWorkDir(rel);
    if (clean === null) return { ok: false, error: `工作目录路径无效：${t}` };
    return { ok: true, rel: clean };
  }
  const clean = cleanRelWorkDir(t);
  if (clean === null) return { ok: false, error: `工作目录必须是相对路径且不能包含 ..：${t}` };
  return { ok: true, rel: clean };
}

function mergeWorkDirs(existing: string[], additions: string[]): string[] {
  const out = [...existing];
  const seen = new Set(existing.map(relKey));
  for (const rel of additions) {
    if (!rel) continue;
    const k = relKey(rel);
    if (!seen.has(k)) {
      seen.add(k);
      out.push(rel);
    }
  }
  return out;
}

/** Resolve any uncommitted text in the input box and merge it with `dirs`. */
export function commitWorkDirDraft(
  basePath: string,
  dirs: string[],
  draft: string,
): { ok: true; dirs: string[] } | { ok: false; error: string } {
  const tokens = draft
    .split(/\r?\n/)
    .map((s) => s.trim())
    .filter(Boolean);
  if (tokens.length === 0) return { ok: true, dirs };
  const added: string[] = [];
  let sawRoot = false;
  for (const tok of tokens) {
    const r = resolveSingleWorkDir(basePath, tok);
    if (!r.ok) return r;
    if (!r.rel) sawRoot = true;
    else added.push(r.rel);
  }
  if (sawRoot && (dirs.length > 0 || added.length > 0)) {
    return { ok: false, error: "不能同时选择工作树根目录与子目录；如需使用整个工作树，请清空已选子目录" };
  }
  return { ok: true, dirs: mergeWorkDirs(dirs, added) };
}

/**
 * Multi-directory selector for combining subdirectories inside a repository / worktree.
 * Supports typing relative paths, native multi-folder browsing, and an in-app expandable
 * directory tree with checkboxes and primary-directory ordering.
 */
export function WorkDirsEditor({
  basePath,
  value,
  onChange,
  draft,
  onDraftChange,
  missing,
  disabled,
  compact,
  onError,
}: {
  basePath: string;
  value: string[];
  onChange: (next: string[]) => void;
  draft: string;
  onDraftChange: (v: string) => void;
  missing?: string[];
  disabled?: boolean;
  compact?: boolean;
  onError?: (msg: string) => void;
}) {
  const [treeOpen, setTreeOpen] = useState(!compact);
  const [treeFilter, setTreeFilter] = useState("");
  const [showIgnored, setShowIgnored] = useState(false);
  const [expanded, setExpanded] = useState<Set<string>>(() => {
    const init = new Set<string>();
    for (const d of value) {
      const parts = d.split("/");
      for (let i = 1; i < parts.length; i++) init.add(parts.slice(0, i).join("/"));
    }
    return init;
  });
  const [children, setChildren] = useState<Record<string, FsEntry[] | string | undefined>>({});

  const loadingRef = useRef<Set<string>>(new Set());
  const basePathRef = useRef(basePath);
  basePathRef.current = basePath;

  const loadDir = useCallback(
    (rel: string) => {
      if (!basePath || loadingRef.current.has(rel)) return;
      loadingRef.current.add(rel);
      const reqBase = basePath;
      api.fsListDir(reqBase, rel).then(
        (list) => {
          if (basePathRef.current !== reqBase) return;
          loadingRef.current.delete(rel);
          setChildren((c) => ({ ...c, [rel]: list.filter((e) => e.dir) }));
        },
        (e) => {
          if (basePathRef.current !== reqBase) return;
          loadingRef.current.delete(rel);
          setChildren((c) => ({ ...c, [rel]: errMsg(e) }));
        },
      );
    },
    [basePath],
  );

  useEffect(() => {
    loadingRef.current.clear();
    setChildren({});
  }, [basePath]);

  useEffect(() => {
    if (!treeOpen || !basePath) return;
    if (children[""] === undefined) loadDir("");
    for (const d of expanded) {
      if (children[d] === undefined) loadDir(d);
    }
  }, [treeOpen, basePath, expanded, children, loadDir]);

  const missingSet = useMemo(() => new Set((missing ?? []).map(relKey)), [missing]);
  const selectedSet = useMemo(() => new Set(value.map(relKey)), [value]);

  const toggleDir = (rel: string) => {
    onError?.("");
    if (selectedSet.has(relKey(rel))) {
      onChange(value.filter((d) => !sameRel(d, rel)));
    } else {
      onChange([...value, rel]);
    }
  };

  const toggleExpand = (rel: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(rel)) next.delete(rel);
      else next.add(rel);
      return next;
    });
  };

  const addDraft = () => {
    const res = commitWorkDirDraft(basePath, value, draft);
    if (!res.ok) {
      onError?.(res.error);
      return;
    }
    onError?.("");
    onChange(res.dirs);
    onDraftChange("");
    // Expand parent folders of newly added directories in the tree.
    setExpanded((prev) => {
      const next = new Set(prev);
      for (const d of res.dirs) {
        const parts = d.split("/");
        for (let i = 1; i < parts.length; i++) next.add(parts.slice(0, i).join("/"));
      }
      return next;
    });
  };

  const browse = async () => {
    const firstValid = value.find((d) => !missingSet.has(relKey(d)));
    const start = firstValid ? effectiveWorkDir(basePath, firstValid) : basePath;
    const picked = await open({ directory: true, multiple: true, defaultPath: start });
    if (!picked) return;
    const list = Array.isArray(picked) ? picked : [picked];
    const added: string[] = [];
    let sawRoot = false;
    for (const p of list) {
      const rel = relTo(basePath, p);
      if (rel === null) {
        onError?.(`所选目录不在基准目录内：${normPath(p)}`);
        return;
      }
      if (!rel) sawRoot = true;
      else added.push(rel);
    }
    if (sawRoot && (value.length > 0 || added.length > 0)) {
      onError?.("不能同时选择工作树根目录与子目录；如需使用整个工作树，请清空已选子目录");
      return;
    }
    onError?.("");
    if (added.length > 0) {
      const next = mergeWorkDirs(value, added);
      onChange(next);
      setExpanded((prev) => {
        const ex = new Set(prev);
        for (const d of added) {
          const parts = d.split("/");
          for (let i = 1; i < parts.length; i++) ex.add(parts.slice(0, i).join("/"));
        }
        return ex;
      });
    }
  };

  const move = (idx: number, delta: -1 | 1) => {
    const j = idx + delta;
    if (j < 0 || j >= value.length) return;
    const next = [...value];
    [next[idx], next[j]] = [next[j], next[idx]];
    onChange(next);
  };

  const makePrimary = (idx: number) => {
    if (idx <= 0 || idx >= value.length) return;
    const next = [value[idx], ...value.filter((_, i) => i !== idx)];
    onChange(next);
  };

  const removeAt = (idx: number) => {
    onError?.("");
    onChange(value.filter((_, i) => i !== idx));
  };

  const q = treeFilter.trim().toLowerCase();

  // Does `rel` or any loaded descendant match the current search filter?
  const subtreeMatches = (rel: string, name: string): boolean => {
    if (!q) return true;
    if (name.toLowerCase().includes(q) || rel.toLowerCase().includes(q)) return true;
    const kids = children[rel];
    if (!Array.isArray(kids)) return false;
    return kids.some((k) => (showIgnored || !k.ignored) && subtreeMatches(rel ? `${rel}/${k.name}` : k.name, k.name));
  };

  const renderLevel = (dir: string, depth: number) => {
    const list = children[dir];
    if (list === undefined) {
      return <div className="wd-tree-note" style={{ paddingLeft: 10 + depth * 14 }}><span className="spinner" /> 加载中…</div>;
    }
    if (typeof list === "string") {
      return <div className="wd-tree-note error" style={{ paddingLeft: 10 + depth * 14 }}>{list}</div>;
    }
    const visible = list.filter((e) => {
      if (!showIgnored && e.ignored) return false;
      const rel = dir ? `${dir}/${e.name}` : e.name;
      return subtreeMatches(rel, e.name);
    });
    if (visible.length === 0) {
      return (
        <div className="wd-tree-note muted" style={{ paddingLeft: 10 + depth * 14 }}>
          {dir === "" ? (q ? "没有匹配的已展开目录" : "没有可选子目录") : "（无子目录）"}
        </div>
      );
    }
    return visible.map((e) => {
      const rel = dir ? `${dir}/${e.name}` : e.name;
      const isOpen = expanded.has(rel);
      const checked = selectedSet.has(relKey(rel));
      const ancestorChecked = !checked && value.some((d) => isUnderRel(rel, d));
      const descCount = value.filter((d) => isUnderRel(d, rel)).length;
      return (
        <div key={rel}>
          <div
            className={`wd-tree-row${checked ? " on" : ""}${e.ignored ? " ignored" : ""}`}
            style={{ paddingLeft: 6 + depth * 14 }}
            title={effectiveWorkDir(basePath, rel)}
          >
            <button
              type="button"
              className={`wd-tree-chev${isOpen ? " open" : ""}`}
              aria-label={isOpen ? "折叠" : "展开"}
              onClick={() => toggleExpand(rel)}
            >
              <Icon name="chevron" size={11} />
            </button>
            <label className="wd-tree-label">
              <input
                type="checkbox"
                checked={checked}
                disabled={disabled}
                onChange={() => toggleDir(rel)}
              />
              <Icon name="folder" size={13} className="tree-icon" />
              <span className="ellipsis">{e.name}</span>
            </label>
            {ancestorChecked && <span className="wd-tree-hint">父目录已选</span>}
            {descCount > 0 && <span className="badge" title={`该目录下已选 ${descCount} 个子目录`}>{descCount}</span>}
          </div>
          {isOpen && renderLevel(rel, depth + 1)}
        </div>
      );
    });
  };

  return (
    <div className={`wd-editor${compact ? " compact" : ""}`}>
      {value.length > 0 ? (
        <div className="wd-selected">
          <div className="wd-selected-head">
            <span className="muted small">
              已选 {value.length} 个工作目录{value.length > 1 ? "（首个为 AI 会话主目录）" : ""}
            </span>
            <button type="button" className="link-btn small" disabled={disabled} onClick={() => { onError?.(""); onChange([]); }}>
              清空
            </button>
          </div>
          <div className="wd-list">
            {value.map((rel, idx) => {
              const isMissing = missingSet.has(relKey(rel));
              return (
                <div key={rel} className={`wd-item${isMissing ? " missing" : ""}`} title={effectiveWorkDir(basePath, rel)}>
                  <Icon name="folder" size={13} />
                  <span className="mono ellipsis grow">{rel}</span>
                  {value.length > 1 && idx === 0 && (
                    <span className="badge wd-primary" title="作为 AI 会话默认工作目录 (cwd) 与外部打开主目录">主目录</span>
                  )}
                  {isMissing && <span className="badge danger">不存在</span>}
                  {value.length > 1 && idx > 0 && (
                    <button
                      type="button"
                      className="btn xs ghost"
                      disabled={disabled}
                      title="设为主工作目录（移至首位）"
                      onClick={() => makePrimary(idx)}
                    >
                      设为主目录
                    </button>
                  )}
                  {value.length > 2 && (
                    <>
                      <button type="button" className="icon-btn xs" disabled={disabled || idx === 0} title="上移" onClick={() => move(idx, -1)}>
                        <Icon name="up" size={11} />
                      </button>
                      <button type="button" className="icon-btn xs" disabled={disabled || idx === value.length - 1} title="下移" onClick={() => move(idx, 1)}>
                        <Icon name="down" size={11} />
                      </button>
                    </>
                  )}
                  <button type="button" className="icon-btn xs" disabled={disabled} title="移除" onClick={() => removeAt(idx)}>
                    <Icon name="x" size={12} />
                  </button>
                </div>
              );
            })}
          </div>
        </div>
      ) : (
        !compact && <div className="muted small">当前默认使用工作树根目录；可在下方勾选或添加多个子目录进行组合。</div>
      )}

      <div className="row">
        <input
          className="input mono"
          disabled={disabled}
          value={draft}
          placeholder="输入相对路径（如 services/payment），回车添加"
          onChange={(e) => { onError?.(""); onDraftChange(e.target.value); }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !disabled && draft.trim()) {
              e.preventDefault();
              addDraft();
            }
          }}
        />
        <button type="button" className="btn" disabled={disabled || !draft.trim()} onClick={addDraft}>添加</button>
        <button type="button" className="btn" disabled={disabled} onClick={browse}>浏览…</button>
        {compact && (
          <button type="button" className="btn" disabled={disabled} onClick={() => setTreeOpen((o) => !o)}>
            {treeOpen ? "收起目录树" : "目录树…"}
          </button>
        )}
      </div>

      {treeOpen && (
        <div className="wd-tree-box">
          <div className="wd-tree-bar">
            <Icon name="search" size={12} />
            <input
              className="wd-tree-search"
              placeholder="筛选已展开目录…"
              value={treeFilter}
              onChange={(e) => setTreeFilter(e.target.value)}
            />
            <label className="wd-tree-opt" title="显示被 .gitignore 忽略的目录">
              <input type="checkbox" checked={showIgnored} onChange={(e) => setShowIgnored(e.target.checked)} />
              <span>忽略目录</span>
            </label>
          </div>
          <div className="wd-tree-body">{renderLevel("", 0)}</div>
        </div>
      )}
    </div>
  );
}

/**
 * Create a standalone worktree. `repoPath` is any worktree of the repository;
 * `mainPath` (the main worktree) decides the default location
 * `<parent>/<name>.worktrees/<branch>`.
 */
export function AddWorktreeDialog({ repoPath, mainPath, preset, onClose, onDone }: {
  repoPath: string;
  mainPath: string;
  preset?: WorktreePreset;
  onClose: () => void;
  onDone: (path: string) => void;
}) {
  const [spec, setSpec] = useState<ItemSpec>({ repoId: "", branch: "wt/feature", createBranch: true, base: null, ...preset });
  const root = `${parentDir(mainPath)}/${baseName(mainPath)}.worktrees`;
  const suggest = (branch: string) => `${root}/${slugify(branch)}`;
  const [path, setPath] = useState(() => suggest(spec.branch));
  const [workDirs, setWorkDirs] = useState<string[]>([]);
  const [draft, setDraft] = useState("");
  const [touched, setTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const onSpec = (v: ItemSpec) => {
    setSpec(v);
    if (!touched) setPath(suggest(v.branch));
  };

  const submit = async () => {
    const resolved = commitWorkDirDraft(repoPath, workDirs, draft);
    if (!resolved.ok) {
      setError(resolved.error);
      return;
    }
    setBusy(true);
    setError("");
    try {
      const p = await api.worktreeAdd(repoPath, {
        path: path.trim(),
        branch: spec.branch,
        createBranch: spec.createBranch,
        base: spec.base,
        workDirs: resolved.dirs,
      });
      useStore.getState().toast(`工作树已创建：${p}`, "success");
      onDone(p);
      onClose();
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title="新建工作树"
      width={660}
      onClose={() => !busy && onClose()}
      footer={
        <>
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || !spec.branch.trim() || !path.trim()} onClick={submit}>{busy ? "创建中…" : "创建"}</button>
        </>
      }
    >
      <div className="field">
        <div className="field-label">分支</div>
        <BranchPicker path={repoPath} value={spec} defaultNew="wt/feature" onChange={onSpec} />
      </div>
      <div className="field">
        <div className="field-label">目录</div>
        <div className="row">
          <input className="input mono" value={path} onChange={(e) => { setTouched(true); setPath(e.target.value); }} />
          <button className="btn" onClick={async () => {
            const p = await open({ directory: true, defaultPath: parentDir(path) });
            if (typeof p === "string") { setTouched(true); setPath(normPath(p)); }
          }}>浏览…</button>
        </div>
        <div className="muted small" style={{ marginTop: 4 }}>目录必须不存在或为空；之后可以把它「加入工作区」（原地引用，不移动）。</div>
      </div>
      <div className="field">
        <div className="field-label">工作目录（可选，支持自由组合多个子目录）</div>
        <WorkDirsEditor
          basePath={repoPath}
          value={workDirs}
          onChange={setWorkDirs}
          draft={draft}
          onDraftChange={setDraft}
          disabled={busy}
          onError={setError}
        />
        <div className="muted small" style={{ marginTop: 4 }}>
          适用于大型单仓：留空默认使用整个工作树；选择单个或多个子目录后，AI 会话、文件视图、终端及工作区引用均聚焦于所选目录组合，创建后可随时增删或调整主目录。
        </div>
      </div>
      {error && <div className="error-box pre-wrap">{error}</div>}
    </Modal>
  );
}

/** Set, modify, reorder, or reset a linked worktree's working directories (relative to the worktree root). */
export function WorkDirDialog({ wt, onClose, onSubmit }: {
  wt: WorktreeEntry;
  onClose: () => void;
  onSubmit: (workDirs: string[]) => Promise<boolean | void>;
}) {
  const [workDirs, setWorkDirs] = useState<string[]>(() => [...(wt.workDirs ?? [])]);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const hasRunning = useStore((s) =>
    s.sessions.some((x) => x.status === "running" && x.scope.kind === "worktree" && samePath(x.scope.id, wt.path)),
  );
  const unsaved = useFiles((s) => dirtyCount(s.scopes[scopeKey({ kind: "worktree", id: wt.path })]));

  const apply = async (nextDirs: string[]) => {
    if (unsaved > 0) {
      const ok = await confirmOk({
        title: "存在未保存的文件",
        message: `该工作树的编辑器中有 ${unsaved} 个未保存的文件，修改工作目录会重新加载文件视图并丢弃未保存的修改。是否继续？`,
        danger: true,
        okText: "继续修改",
      });
      if (!ok) return;
    }
    setBusy(true);
    setError("");
    try {
      const ok = await onSubmit(nextDirs);
      if (ok !== false) onClose();
    } catch (e) {
      setError(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  const save = async () => {
    const resolved = commitWorkDirDraft(wt.path, workDirs, draft);
    if (!resolved.ok) {
      setError(resolved.error);
      return;
    }
    await apply(resolved.dirs);
  };

  const previewDirs = useMemo(() => {
    const res = commitWorkDirDraft(wt.path, workDirs, draft);
    return res.ok ? res.dirs : workDirs;
  }, [wt.path, workDirs, draft]);

  const primaryPreview = primaryWorkDir(wt.path, previewDirs);

  return (
    <Modal
      title="设置工作目录"
      width={660}
      onClose={() => !busy && onClose()}
      footer={
        <>
          {(wt.workDirs.length > 0 || workDirs.length > 0) && (
            <button className="btn" disabled={busy || hasRunning} onClick={() => apply([])}>
              恢复为根目录
            </button>
          )}
          <div className="grow" />
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || hasRunning} onClick={save}>
            {busy ? "保存中…" : "保存"}
          </button>
        </>
      }
    >
      <div className="field">
        <div className="field-label">工作树根目录</div>
        <div className="mono small muted pre-wrap">{wt.path}</div>
      </div>
      <div className="field">
        <div className="field-label">工作目录组合（相对工作树根目录，留空表示根目录）</div>
        <WorkDirsEditor
          basePath={wt.path}
          value={workDirs}
          onChange={setWorkDirs}
          draft={draft}
          onDraftChange={setDraft}
          missing={wt.missingWorkDirs}
          disabled={busy || hasRunning}
          onError={setError}
        />
        <div className="hint mono">
          {previewDirs.length <= 1
            ? `生效路径：${primaryPreview}`
            : `主目录 (cwd)：${primaryPreview} · 共 ${previewDirs.length} 个组合目录`}
        </div>
      </div>
      <div className="muted small pre-wrap">
        修改后将同步作用于该工作树的 AI 会话（多目录时以首个目录为主目录 cwd，其余目录自动授权并注入路径上下文；已有会话续聊自动迁移上下文）、文件视图、终端可选目录与外部打开方式。
        {wt.workspaces.length > 0 && `\n已加入的工作区「${wt.workspaces.map((x) => x.name).join("」「")}」也会同步继承此工作目录组合，并自动更新 AGENTS.md / CLAUDE.md / .code-workspace。`}
      </div>
      {hasRunning && <div className="error-box">该工作树有正在运行的 AI 会话，请等待本轮结束后再修改工作目录。</div>}
      {error && <div className="error-box pre-wrap">{error}</div>}
    </Modal>
  );
}

/** Pick a workspace to add a worktree to; it stays where it is. */
export function AddToWorkspaceDialog({ wt, onClose, onSubmit }: { wt: WorktreeEntry; onClose: () => void; onSubmit: (wsId: string) => Promise<void> }) {
  const workspaces = useStore((s) => s.workspaces).filter((w) => !wt.workspaces.some((x) => x.id === w.id));
  const [wsId, setWsId] = useState(workspaces[0]?.id ?? "");
  const [busy, setBusy] = useState(false);
  const ws = workspaces.find((w) => w.id === wsId);
  return (
    <Modal
      title="加入工作区"
      width={520}
      onClose={() => !busy && onClose()}
      footer={
        <>
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          <button className="btn primary" disabled={busy || !ws} onClick={async () => { setBusy(true); await onSubmit(wsId); setBusy(false); onClose(); }}>
            {busy ? "加入中…" : "加入"}
          </button>
        </>
      }
    >
      {workspaces.length === 0 ? (
        <div className="empty">{wt.workspaces.length ? "它已在所有工作区中" : "还没有工作区，请先新建一个工作区"}</div>
      ) : (
        <>
          <div className="field">
            <div className="field-label">目标工作区</div>
            <select className="input" value={wsId} onChange={(e) => setWsId(e.target.value)}>
              {workspaces.map((w) => <option key={w.id} value={w.id}>{w.name}</option>)}
            </select>
          </div>
          <p className="muted small pre-wrap">
            {wt.path}
            {wt.workDirs.length > 0 ? `\n工作目录：${wt.workDirs.join("、")}（加入后工作区将自动继承此工作目录组合）` : ""}
            {"\n"}会原地加入工作区，不会移动；分支、未提交的改动和它自己的 AI 会话保持不变。{wt.workspaces.length ? `\n它已属于：${wt.workspaces.map((w) => w.name).join("、")}` : ""}
          </p>
        </>
      )}
    </Modal>
  );
}
