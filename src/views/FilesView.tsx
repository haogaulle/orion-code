import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../lib/api";
import { run, scopeKey, useStore } from "../lib/store";
import { getBuffer, isVirtualRoot, isWsRoot, isWtRoot, joinPath, parentRel, relOf, useFiles, type OpenFile } from "../lib/files";
import type { ChangedFile, FsEntry, Scope } from "../lib/types";
import { baseName, errMsg, STATUS_LETTER } from "../lib/util";
import { CodeEditor, languageFor } from "../components/CodeEditor";
import { MenuItem, openMenu } from "../components/ContextMenu";
import { confirmDialog, confirmOk, promptDialog } from "../components/Dialogs";
import { Icon } from "../components/Icon";
import { Loading } from "../components/Loading";
import { Modal } from "../components/Modal";
import { useScopeChanges } from "./ChangesPanel";

const isWin = navigator.userAgent.includes("Windows");
const ck = (rel: string) => (isWin ? rel.toLowerCase() : rel);

function fmtSize(n: number) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

function copy(text: string) {
  navigator.clipboard.writeText(text).then(
    () => useStore.getState().toast("已复制", "success"),
    (e) => useStore.getState().toast(errMsg(e), "error"),
  );
}

function useLocalBool(key: string, init: boolean): [boolean, (v: boolean) => void] {
  const [v, setV] = useState(() => {
    try {
      const s = localStorage.getItem(key);
      return s === null ? init : s === "1";
    } catch {
      return init;
    }
  });
  const set = (x: boolean) => {
    setV(x);
    try {
      localStorage.setItem(key, x ? "1" : "0");
    } catch {
      /* ignore */
    }
  };
  return [v, set];
}

/** Git status per path (relative to the view root), plus folders that contain changes. */
function useGitMarks(scope: Scope, root: string) {
  const { changes } = useScopeChanges(scope);
  return useMemo(() => {
    const files = new Map<string, ChangedFile["status"]>();
    const dirs = new Set<string>();
    for (const repo of changes ?? [])
      for (const f of repo.files) {
        if (f.status === "deleted") continue;
        const rel = relOf(root, f.abs);
        if (rel === null) continue;
        files.set(ck(rel), f.status);
        for (let d = parentRel(rel); d; d = parentRel(d)) dirs.add(ck(d));
      }
    return { files, dirs };
  }, [changes, root]);
}

export interface FilesViewProps {
  scope: Scope;
  root: string;
  /** Optional mount signature for virtual multi-dir roots so changing mounted dirs reloads cleanly. */
  rootSig?: string;
  rootName: string;
  /** Top-level folders that are repositories / worktrees of a workspace: folder name → branch/label. */
  repoDirs?: Record<string, string>;
  /** Top-level mounted working directories of a multi-dir worktree: folder name → relative path hint. */
  dirBadges?: Record<string, string>;
  onTerminal?: (absDir: string, label: string) => void;
}

export function FilesView({ scope, root, rootSig, rootName, repoDirs, dirBadges, onTerminal }: FilesViewProps) {
  const key = scopeKey(scope);
  const files = useFiles((s) => s.scopes[key]);
  const [quick, setQuick] = useState(false);
  const [treeW, setTreeW] = useState(() => Number(localStorage.getItem("files.treeWidth")) || 260);
  const [wrap, setWrap] = useLocalBool("files.wrap", false);
  const marks = useGitMarks(scope, root);
  const gitTick = useStore((s) => s.gitTick);

  useEffect(() => {
    useFiles.getState().ensure(key, root, rootSig ?? "");
  }, [key, root, rootSig]);

  // Pick up edits made outside the editor (AI sessions, other editors, git).
  useEffect(() => {
    const check = () => useFiles.getState().checkExternal(key);
    check();
    const t = setInterval(check, 2500);
    window.addEventListener("focus", check);
    return () => {
      clearInterval(t);
      window.removeEventListener("focus", check);
    };
  }, [key, gitTick]);

  const active = files?.open.find((f) => f.rel === files.active) ?? null;

  const closeTabs = useCallback(
    async (rels: string[]) => {
      const st = useFiles.getState();
      const open = st.scopes[key]?.open ?? [];
      const dirty = open.filter((f) => rels.includes(f.rel) && f.dirty);
      if (dirty.length) {
        const r = await confirmDialog({
          title: "保存修改",
          message: dirty.length === 1 ? `是否保存对「${dirty[0].rel}」的修改？` : `是否保存以下 ${dirty.length} 个文件的修改？\n${dirty.map((f) => f.rel).join("\n")}`,
          okText: "保存",
          altText: "不保存",
        });
        if (!r.ok && !r.alt) return;
        if (r.ok) for (const f of dirty) if (!(await st.save(key, f.rel))) return;
      }
      for (const rel of rels) useFiles.getState().closeFile(key, rel);
    },
    [key],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = isWin || !navigator.userAgent.includes("Mac") ? e.ctrlKey : e.metaKey;
      const st = useFiles.getState();
      const cur = st.scopes[key];
      if (mod && !e.shiftKey && !e.altKey && e.code === "KeyS") {
        e.preventDefault();
        if (cur?.active) st.save(key, cur.active);
      } else if (mod && e.shiftKey && !e.altKey && e.code === "KeyS") {
        e.preventDefault();
        for (const f of cur?.open ?? []) if (f.dirty) st.save(key, f.rel);
      } else if (mod && !e.shiftKey && !e.altKey && e.code === "KeyP") {
        e.preventDefault();
        setQuick(true);
      } else if (mod && !e.shiftKey && !e.altKey && e.code === "KeyW") {
        e.preventDefault();
        if (cur?.active) closeTabs([cur.active]);
      } else if (e.altKey && !mod && !e.shiftKey && e.code === "KeyZ") {
        e.preventDefault();
        setWrap(!wrap);
      } else if (e.ctrlKey && (e.code === "Tab" || e.code === "PageDown" || e.code === "PageUp") && cur && cur.open.length > 1) {
        e.preventDefault();
        const back = e.shiftKey || e.code === "PageUp";
        const i = cur.open.findIndex((f) => f.rel === cur.active);
        const n = cur.open.length;
        st.activate(key, cur.open[(i + (back ? n - 1 : 1)) % n].rel);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [key, wrap, setWrap, closeTabs]);

  const dragTree = (e: React.MouseEvent) => {
    e.preventDefault();
    const x0 = e.clientX;
    const w0 = treeW;
    let w = w0;
    const move = (ev: MouseEvent) => {
      w = Math.max(160, Math.min(640, w0 + ev.clientX - x0));
      setTreeW(w);
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      try {
        localStorage.setItem("files.treeWidth", String(w));
      } catch {
        /* ignore */
      }
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  if (!files) return <Loading className="fill" />;

  return (
    <div className="files-view" style={{ gridTemplateColumns: `${treeW}px 5px 1fr` }}>
      <FileTree scopeKey={key} root={root} rootSig={rootSig} rootName={rootName} marks={marks} repoDirs={repoDirs} dirBadges={dirBadges} onTerminal={onTerminal} onQuickOpen={() => setQuick(true)} />
      <div className="files-divider" onMouseDown={dragTree} onDoubleClick={() => setTreeW(260)} />
      <div className="editor-area">
        <EditorTabs scopeKey={key} root={root} files={files.open} active={files.active} onClose={closeTabs} marks={marks.files} />
        {!active ? (
          <div className="empty editor-empty">
            <Icon name="file" size={36} />
            <div>在左侧选择文件查看或编辑</div>
            <div className="muted small">
              <kbd>Ctrl</kbd>+<kbd>P</kbd> 按文件名快速打开 · <kbd>Ctrl</kbd>+<kbd>S</kbd> 保存 · <kbd>Ctrl</kbd>+<kbd>F</kbd> 查找替换
            </div>
          </div>
        ) : (
          <EditorPane key={active.rel} scopeKey={key} root={root} file={active} wrap={wrap} setWrap={setWrap} />
        )}
      </div>
      {quick && (
        <QuickOpen
          root={root}
          rootSig={rootSig}
          onClose={() => setQuick(false)}
          onPick={(rel) => {
            setQuick(false);
            useFiles.getState().openFile(key, root, rel, { pin: true });
            revealInTree(key, rel);
          }}
        />
      )}
    </div>
  );
}

/** Expand the folders above `rel` so it shows in the tree, and scroll to it. */
function revealInTree(key: string, rel: string) {
  const st = useFiles.getState();
  const exp = new Set(st.scopes[key]?.expanded ?? []);
  for (let d = parentRel(rel); d; d = parentRel(d)) exp.add(d);
  st.setExpanded(key, [...exp]);
  setTimeout(() => document.querySelector(`.tree-row[data-rel="${CSS.escape(rel)}"]`)?.scrollIntoView({ block: "nearest" }), 80);
}

// ---------- tree ----------

type Marks = ReturnType<typeof useGitMarks>;

interface TreeCtx {
  scopeKey: string;
  root: string;
  children: Record<string, FsEntry[] | string | undefined>;
  expanded: Set<string>;
  active: string | null;
  sel: string | null;
  marks: Marks;
  repoDirs?: Record<string, string>;
  dirBadges?: Record<string, string>;
  click: (rel: string, e: FsEntry) => void;
  dbl: (rel: string, e: FsEntry) => void;
  menu: (ev: React.MouseEvent, rel: string, e: FsEntry | null) => void;
}

function FileTree({ scopeKey: key, root, rootSig, rootName, marks, repoDirs, dirBadges, onTerminal, onQuickOpen }: {
  scopeKey: string;
  root: string;
  rootSig?: string;
  rootName: string;
  marks: Marks;
  repoDirs?: Record<string, string>;
  dirBadges?: Record<string, string>;
  onTerminal?: (absDir: string, label: string) => void;
  onQuickOpen: () => void;
}) {
  const expandedList = useFiles((s) => s.scopes[key]?.expanded ?? []);
  const active = useFiles((s) => s.scopes[key]?.active ?? null);
  const expanded = useMemo(() => new Set(expandedList), [expandedList]);
  const [children, setChildren] = useState<Record<string, FsEntry[] | string | undefined>>({});
  const [sel, setSel] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const gitTick = useStore((s) => s.gitTick);
  const bodyRef = useRef<HTMLDivElement>(null);

  const loadDir = useCallback(
    (rel: string) =>
      api.fsListDir(root, rel).then(
        (list) => setChildren((c) => ({ ...c, [rel]: list })),
        (e) => setChildren((c) => ({ ...c, [rel]: errMsg(e) })),
      ),
    [root],
  );

  const refresh = useCallback(() => {
    setLoading(true);
    const dirs = ["", ...useFiles.getState().scopes[key]?.expanded ?? []];
    Promise.all(dirs.map(loadDir)).finally(() => setLoading(false));
  }, [key, loadDir]);

  useEffect(() => {
    setChildren({});
  }, [root, rootSig]);

  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh, gitTick, rootSig]);

  // Load folders as they are expanded.
  useEffect(() => {
    for (const d of expandedList) if (children[d] === undefined) loadDir(d);
  }, [expandedList]); // eslint-disable-line react-hooks/exhaustive-deps

  // Keep the selection on the file being edited.
  useEffect(() => {
    if (active) setSel(active);
  }, [active]);

  const st = () => useFiles.getState();
  const abs = (rel: string) => joinPath(root, rel);

  const newEntry = async (dirRel: string, dir: boolean) => {
    const name = await promptDialog({
      title: dir ? "新建文件夹" : "新建文件",
      label: `位置：${dirRel ? dirRel + "/" : rootName + "/"}（可输入 a/b/c 一次创建多级）`,
      placeholder: dir ? "文件夹名" : "文件名",
    });
    if (!name?.trim()) return;
    const rel = (dirRel ? dirRel + "/" : "") + name.trim().replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
    const made = await run(() => api.fsCreate(root, rel, dir));
    if (made === undefined) return;
    const exp = new Set(st().scopes[key]?.expanded ?? []);
    for (let d = dir ? made : parentRel(made); d; d = parentRel(d)) exp.add(d);
    st().setExpanded(key, [...exp]);
    refresh();
    setSel(made);
    if (!dir) st().openFile(key, root, made, { pin: true });
    useStore.getState().bumpGit();
  };

  const rename = async (rel: string) => {
    const name = await promptDialog({ title: "重命名", label: `当前：${rel}（可包含 / 以移动到其他文件夹）`, initial: baseName(rel) });
    if (!name?.trim() || name.trim() === baseName(rel)) return;
    const parent = parentRel(rel);
    const to = (parent ? parent + "/" : "") + name.trim().replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
    const done = await run(() => api.fsRename(root, rel, to));
    if (done === undefined) return;
    st().moved(key, rel, done);
    setSel(done);
    refresh();
    useStore.getState().bumpGit();
  };

  const remove = async (rel: string, e: FsEntry) => {
    const dirtyInside = st().scopes[key]?.open.some((f) => f.dirty && (f.rel === rel || f.rel.startsWith(rel + "/")));
    const ok = await confirmOk({
      title: e.dir ? "删除文件夹" : "删除文件",
      message: `永久删除「${rel}」${e.dir ? "及其中的全部内容" : ""}？\n此操作不会进入回收站，无法撤销。${dirtyInside ? "\n其中有未保存的修改，也将一并丢弃。" : ""}`,
      danger: true,
      okText: "删除",
    });
    if (!ok) return;
    if ((await run(() => api.fsDelete(root, rel))) === undefined) return;
    st().removed(key, rel);
    refresh();
    useStore.getState().bumpGit();
  };

  const menu = (ev: React.MouseEvent, rel: string, e: FsEntry | null) => {
    const isDir = !e || e.dir;
    const dirRel = isDir ? rel : parentRel(rel);
    // A virtual root (workspace or multi-workdir worktree) lists mounted folders at top level: nothing can be made or renamed there.
    const virt = isVirtualRoot(root);
    const member = virt && !!rel && !rel.includes("/");
    setSel(rel || null);
    const items: MenuItem[] = [];
    if (e && !e.dir) items.push({ label: "打开", onClick: () => st().openFile(key, root, rel, { pin: true }) }, { separator: true });
    if (!virt || dirRel) {
      items.push(
        { label: "新建文件…", onClick: () => newEntry(dirRel, false) },
        { label: "新建文件夹…", onClick: () => newEntry(dirRel, true) },
      );
    }
    if (e && !member) {
      items.push(
        { separator: true },
        { label: "重命名…", onClick: () => rename(rel) },
        { label: "删除…", danger: true, onClick: () => remove(rel, e) },
      );
    }
    items.push(
      { separator: true },
      { label: "复制路径", onClick: () => copy(abs(rel)) },
      ...(rel ? [{ label: "复制相对路径", onClick: () => copy(rel) }] : []),
      { label: isDir ? "在文件管理器中打开" : "在文件管理器中显示", onClick: () => run(() => api.openPath(abs(dirRel), "explorer")) },
    );
    if (onTerminal) items.push({ label: "在终端中打开", onClick: () => onTerminal(abs(dirRel), dirRel ? baseName(dirRel) : rootName) });
    if (!e) items.push({ separator: true }, { label: "全部折叠", onClick: () => st().setExpanded(key, []) });
    openMenu(ev, items);
  };

  const ctx: TreeCtx = {
    scopeKey: key,
    root,
    children,
    expanded,
    active,
    sel,
    marks,
    repoDirs,
    dirBadges,
    click: (rel, e) => {
      setSel(rel);
      if (e.dir) st().toggleDir(key, rel);
      else st().openFile(key, root, rel);
    },
    dbl: (rel, e) => {
      if (!e.dir) st().openFile(key, root, rel, { pin: true });
    },
    menu,
  };

  // F2 / Delete / arrows on the selected row while the tree has focus.
  const onKeyDown = (ev: React.KeyboardEvent) => {
    if (!sel) return;
    const parent = parentRel(sel);
    const entry = (Array.isArray(children[parent]) ? (children[parent] as FsEntry[]) : []).find((x) => x.name === baseName(sel));
    if (!entry) return;
    if (ev.key === "F2") {
      ev.preventDefault();
      rename(sel);
    } else if (ev.key === "Delete") {
      ev.preventDefault();
      remove(sel, entry);
    } else if (ev.key === "Enter") {
      ev.preventDefault();
      ctx.dbl(sel, entry);
      if (entry.dir) st().toggleDir(key, sel);
    } else if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      ev.preventDefault();
      const rows = [...(bodyRef.current?.querySelectorAll<HTMLElement>(".tree-row") ?? [])];
      const i = rows.findIndex((r) => r.dataset.rel === sel);
      const next = rows[i + (ev.key === "ArrowDown" ? 1 : -1)];
      if (next?.dataset.rel !== undefined) {
        setSel(next.dataset.rel);
        next.scrollIntoView({ block: "nearest" });
      }
    } else if (ev.key === "ArrowRight" && entry.dir) {
      ev.preventDefault();
      st().toggleDir(key, sel, true);
    } else if (ev.key === "ArrowLeft") {
      ev.preventDefault();
      if (entry.dir && expanded.has(sel)) st().toggleDir(key, sel, false);
      else if (parent) setSel(parent);
    }
  };

  // Folder the toolbar's new file / folder buttons create in: the selected folder, or the selected
  // file's; in a virtual root never its top level (a mount row stands for its own folder there).
  const newTarget = () => {
    const d = sel && expanded.has(sel) ? sel : sel ? parentRel(sel) : "";
    return !d && sel && isVirtualRoot(root) ? sel.split("/")[0] : d;
  };

  const top = children[""];
  return (
    <div className="file-tree">
      <div className="panel-tabs">
        <span className="grow ellipsis" title={joinPath(root, "")}>{rootName}</span>
        <button className="icon-btn" title="按文件名快速打开 (Ctrl+P)" onClick={onQuickOpen}><Icon name="search" size={13} /></button>
        <button className="icon-btn" title="新建文件" onClick={() => newEntry(newTarget(), false)}><Icon name="file" size={13} /></button>
        <button className="icon-btn" title="新建文件夹" onClick={() => newEntry(newTarget(), true)}><Icon name="folder" size={13} /></button>
        <button className={`icon-btn ${loading ? "spinning" : ""}`} title="刷新" onClick={refresh}><Icon name="refresh" size={13} /></button>
        <button className="icon-btn" title="全部折叠" onClick={() => st().setExpanded(key, [])}><Icon name="collapse" size={13} /></button>
      </div>
      <div className="tree-body" ref={bodyRef} tabIndex={0} onKeyDown={onKeyDown} onContextMenu={(ev) => menu(ev, "", null)}>
        {top === undefined ? (
          <Loading />
        ) : typeof top === "string" ? (
          <div className="error-box small">{top}</div>
        ) : top.length === 0 ? (
          <div className="muted small pad">
            {isWsRoot(root) ? "工作区中还没有仓库或工作树" : isWtRoot(root) ? "没有可用的工作目录" : "空文件夹"}
          </div>
        ) : (
          <TreeLevel ctx={ctx} dir="" depth={0} />
        )}
      </div>
    </div>
  );
}

const TreeLevel = memo(function TreeLevel({ ctx, dir, depth }: { ctx: TreeCtx; dir: string; depth: number }) {
  const list = ctx.children[dir];
  if (list === undefined) return <div className="tree-note" style={{ paddingLeft: 22 + depth * 12 }}><span className="spinner" /></div>;
  if (typeof list === "string") return <div className="tree-note error" style={{ paddingLeft: 22 + depth * 12 }}>{list}</div>;
  if (list.length === 0) return <div className="tree-note muted" style={{ paddingLeft: 22 + depth * 12 }}>（空）</div>;
  return (
    <>
      {list.map((e) => {
        const rel = dir ? `${dir}/${e.name}` : e.name;
        const open = e.dir && ctx.expanded.has(rel);
        const st = e.dir ? undefined : ctx.marks.files.get(ck(rel));
        const dirChanged = e.dir && ctx.marks.dirs.has(ck(rel));
        const branch = depth === 0 && e.dir ? ctx.repoDirs?.[e.name] : undefined;
        const dirHint = depth === 0 && e.dir ? ctx.dirBadges?.[e.name] : undefined;
        const badgeText = branch || dirHint;
        return (
          <div key={e.name}>
            <div
              className={`tree-row ${ctx.sel === rel ? "sel" : ""} ${ctx.active === rel ? "active" : ""} ${e.ignored ? "ignored" : ""} ${st ? `git-${st}` : ""} ${dirChanged ? "git-dir" : ""}`}
              data-rel={rel}
              style={{ paddingLeft: 6 + depth * 12 }}
              title={`${rel}${e.dir ? "" : `\n${fmtSize(e.size)}`}${e.symlink ? "\n符号链接" : ""}${e.ignored ? "\n已被 .gitignore 忽略" : ""}`}
              onClick={() => ctx.click(rel, e)}
              onDoubleClick={() => ctx.dbl(rel, e)}
              onContextMenu={(ev) => ctx.menu(ev, rel, e)}
            >
              <span className={`tree-chev ${open ? "open" : ""}`}>{e.dir && <Icon name="chevron" size={11} />}</span>
              <Icon name={branch !== undefined ? "repo" : e.dir ? "folder" : "file"} size={13} className="tree-icon" />
              <span className="tree-name ellipsis">{e.name}</span>
              {badgeText && <span className="tree-branch ellipsis">{badgeText}</span>}
              {e.symlink && <span className="muted small">↪</span>}
              {st && <span className={`tree-st st-${st}`}>{STATUS_LETTER[st]}</span>}
              {dirChanged && <span className="tree-dot" />}
            </div>
            {open && <TreeLevel ctx={ctx} dir={rel} depth={depth + 1} />}
          </div>
        );
      })}
    </>
  );
});

// ---------- editor ----------

function EditorTabs({ scopeKey: key, root, files, active, onClose, marks }: {
  scopeKey: string;
  root: string;
  files: OpenFile[];
  active: string | null;
  onClose: (rels: string[]) => void;
  marks: Map<string, string>;
}) {
  const st = useFiles.getState();
  const onRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    onRef.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [active]);
  if (!files.length) return null;
  return (
    <div className="editor-tabs">
      {files.map((f) => {
        const m = marks.get(ck(f.rel));
        return (
          <div
            key={f.rel}
            ref={f.rel === active ? onRef : undefined}
            className={`editor-tab ${f.rel === active ? "on" : ""} ${f.preview ? "preview" : ""} ${f.dirty ? "dirty" : ""} ${m ? `git-${m}` : ""}`}
            title={`${f.rel}${f.preview ? "\n预览（双击固定）" : ""}`}
            onClick={() => st.activate(key, f.rel)}
            onDoubleClick={() => st.pin(key, f.rel)}
            onMouseDown={(e) => {
              if (e.button === 1) {
                e.preventDefault();
                onClose([f.rel]);
              }
            }}
            onContextMenu={(e) =>
              openMenu(e, [
                { label: "关闭", onClick: () => onClose([f.rel]) },
                { label: "关闭其他", disabled: files.length < 2, onClick: () => onClose(files.filter((x) => x.rel !== f.rel).map((x) => x.rel)) },
                { label: "关闭已保存", onClick: () => onClose(files.filter((x) => !x.dirty).map((x) => x.rel)) },
                { label: "全部关闭", onClick: () => onClose(files.map((x) => x.rel)) },
                { separator: true },
                { label: "固定", disabled: !f.preview, onClick: () => st.pin(key, f.rel) },
                { label: "在文件树中显示", onClick: () => revealInTree(key, f.rel) },
                { label: "复制路径", onClick: () => copy(joinPath(root, f.rel)) },
                { label: "复制相对路径", onClick: () => copy(f.rel) },
              ])
            }
          >
            <span className="ellipsis">{baseName(f.rel)}</span>
            {f.external === "deleted" && <span className="del small">已删除</span>}
            <button
              className="editor-tab-x"
              title={f.dirty ? "未保存（点击关闭）" : "关闭 (Ctrl+W)"}
              onClick={(e) => {
                e.stopPropagation();
                onClose([f.rel]);
              }}
            >
              <span className="dirty-dot" />
              <Icon name="x" size={12} />
            </button>
          </div>
        );
      })}
    </div>
  );
}

function EditorPane({ scopeKey: key, root, file, wrap, setWrap }: {
  scopeKey: string;
  root: string;
  file: OpenFile;
  wrap: boolean;
  setWrap: (v: boolean) => void;
}) {
  const [cursor, setCursor] = useState<[number, number, number]>([1, 1, 0]);
  const buf = file.kind === "text" ? getBuffer(key, file.rel) : undefined;
  const st = useFiles.getState();
  const lang = useMemo(() => languageFor(baseName(file.rel))?.name ?? "纯文本", [file.rel]);
  const onDirty = useCallback((d: boolean) => useFiles.getState().setDirty(key, file.rel, d), [key, file.rel]);
  const onCursor = useCallback((l: number, c: number, s: number) => setCursor([l, c, s]), []);

  const discard = async () => {
    if (await confirmOk({ title: "放弃修改", message: `放弃对「${file.rel}」的全部未保存修改，恢复为磁盘上的内容？`, danger: true, okText: "放弃" })) st.reload(key, file.rel);
  };

  return (
    <div className="editor-pane">
      <div className="editor-crumbs mono ellipsis" title={joinPath(root, file.rel)}>
        {file.rel.split("/").map((p, i, a) => (
          <span key={i} className={i === a.length - 1 ? "last" : ""}>
            {p}
            {i < a.length - 1 && <Icon name="chevron" size={10} />}
          </span>
        ))}
      </div>
      {file.external === "changed" && (
        <div className="editor-banner warn">
          <span className="grow">此文件已在磁盘上被修改（可能来自 AI 会话或其他程序），而你有未保存的修改。</span>
          <button className="btn xs" onClick={() => st.reload(key, file.rel)}>重新加载（丢弃我的修改）</button>
          <button className="btn xs primary" onClick={() => st.save(key, file.rel, true)}>用我的版本覆盖</button>
        </div>
      )}
      {file.external === "deleted" && (
        <div className="editor-banner danger">
          <span className="grow">此文件已在磁盘上被删除。{file.kind === "text" ? "保存会重新创建它。" : ""}</span>
          {file.kind === "text" && <button className="btn xs" onClick={() => st.save(key, file.rel, true)}>重新保存</button>}
          <button className="btn xs" onClick={() => st.closeFile(key, file.rel)}>关闭</button>
        </div>
      )}
      <div className="editor-body">
        {file.status === "loading" ? (
          <Loading className="fill" />
        ) : file.status === "error" ? (
          <div className="empty">
            <div className="error-box">{file.error}</div>
            <button className="btn sm" onClick={() => st.reload(key, file.rel)}><Icon name="refresh" size={13} /> 重试</button>
          </div>
        ) : file.kind === "image" ? (
          <div className="image-preview">
            <img src={file.dataUrl ?? ""} alt={file.rel} />
          </div>
        ) : file.kind === "text" && buf ? (
          <CodeEditor key={`${buf.id}:${file.version}`} buf={buf} name={baseName(file.rel)} wrap={wrap} autoFocus={!file.preview} reveal={file.reveal} onDirty={onDirty} onCursor={onCursor} />
        ) : (
          <div className="empty editor-empty">
            <Icon name="file" size={32} />
            <div>{file.kind === "large" ? `文件过大（${fmtSize(file.size)}），不在编辑器中打开` : "二进制文件或不支持的文本编码，无法显示"}</div>
            <button className="btn sm" onClick={() => run(() => api.openPath(joinPath(root, file.rel), "explorer"))}>在文件管理器中显示</button>
          </div>
        )}
      </div>
      <div className="editor-status">
        {file.kind === "text" ? (
          <>
            <span>行 {cursor[0]}，列 {cursor[1]}{cursor[2] > 0 ? `（已选择 ${cursor[2]}）` : ""}</span>
            <span title="保存时使用的编码">{file.encoding.toUpperCase()}</span>
            <span title="保存时使用的换行符">{file.eol === "\r\n" ? "CRLF" : "LF"}</span>
            <span>{lang}</span>
            <button className={`status-btn ${wrap ? "on" : ""}`} title="自动换行 (Alt+Z)" onClick={() => setWrap(!wrap)}>自动换行</button>
            <div className="grow" />
            {file.dirty && <button className="status-btn" onClick={discard}>放弃修改</button>}
            <button className="btn xs primary" disabled={!file.dirty || file.saving} onClick={() => st.save(key, file.rel)}>
              {file.saving ? <span className="spinner" /> : <Icon name="check" size={12} />} 保存
            </button>
          </>
        ) : (
          <>
            <span>{fmtSize(file.size)}</span>
            <div className="grow" />
          </>
        )}
      </div>
    </div>
  );
}

// ---------- quick open ----------

const indexCache = new Map<string, { at: number; list: string[] }>();

/** Fuzzy score of `path` for query `q` (lower case, no spaces); null when it does not match. */
function score(q: string, path: string): number | null {
  const p = path.toLowerCase();
  const name = p.slice(p.lastIndexOf("/") + 1);
  const ni = name.indexOf(q);
  if (ni >= 0) return 3000 - (ni === 0 ? 0 : 500) - name.length - p.length / 100;
  const pi = p.indexOf(q);
  if (pi >= 0) return 2000 - p.length;
  // Characters in order; runs of consecutive characters and name hits score higher.
  let s = 0;
  let j = 0;
  let run = 0;
  const nameStart = p.length - name.length;
  for (let i = 0; i < p.length && j < q.length; i++) {
    if (p[i] === q[j]) {
      run++;
      s += 1 + run * 2 + (i >= nameStart ? 3 : 0) + (i === 0 || "/-_.".includes(p[i - 1]) ? 4 : 0);
      j++;
    } else run = 0;
  }
  return j === q.length ? s - p.length / 50 : null;
}

function QuickOpen({
  root,
  rootSig,
  onClose,
  onPick,
}: {
  root: string;
  rootSig?: string;
  onClose: () => void;
  onPick: (rel: string) => void;
}) {
  const cacheKey = rootSig ? `${root}\u0000${rootSig}` : root;
  const [list, setList] = useState<string[] | null>(() => indexCache.get(cacheKey)?.list ?? null);
  const [err, setErr] = useState("");
  const [q, setQ] = useState("");
  const [i, setI] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const c = indexCache.get(cacheKey);
    if (c && Date.now() - c.at < 15000) {
      setList(c.list);
      return;
    }
    let stale = false;
    api.fsIndex(root).then(
      (l) => {
        if (stale) return;
        indexCache.set(cacheKey, { at: Date.now(), list: l });
        setList(l);
      },
      (e) => {
        if (!stale) setErr(errMsg(e));
      },
    );
    return () => {
      stale = true;
    };
  }, [root, cacheKey]);

  const hits = useMemo(() => {
    if (!list) return [];
    const query = q.trim().toLowerCase().replace(/\\/g, "/").replace(/\s+/g, "");
    if (!query) return list.slice(0, 200);
    const out: [number, string][] = [];
    for (const p of list) {
      const s = score(query, p);
      if (s !== null) out.push([s, p]);
    }
    out.sort((a, b) => b[0] - a[0]);
    return out.slice(0, 200).map((x) => x[1]);
  }, [list, q]);

  useEffect(() => setI(0), [q]);
  useEffect(() => {
    listRef.current?.querySelector(".qo-row.on")?.scrollIntoView({ block: "nearest" });
  }, [i]);

  return (
    <Modal title="快速打开文件" onClose={onClose} width={620}>
      <input
        className="input"
        autoFocus
        placeholder="输入文件名或路径（支持模糊匹配）"
        value={q}
        onChange={(e) => setQ(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") {
            e.preventDefault();
            setI((x) => Math.min(x + 1, hits.length - 1));
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            setI((x) => Math.max(x - 1, 0));
          } else if (e.key === "Enter" && hits[i]) {
            e.preventDefault();
            onPick(hits[i]);
          }
        }}
      />
      <div className="qo-list" ref={listRef}>
        {err ? <div className="error-box small">{err}</div> : !list ? <Loading /> : hits.length === 0 ? <div className="muted small pad">没有匹配的文件</div> : hits.map((p, n) => (
          <div key={p} className={`qo-row ${n === i ? "on" : ""}`} onMouseMove={() => setI(n)} onClick={() => onPick(p)}>
            <Icon name="file" size={13} />
            <span className="qo-name">{baseName(p)}</span>
            <span className="qo-dir ellipsis">{parentRel(p)}</span>
          </div>
        ))}
      </div>
      {list && <div className="muted small" style={{ marginTop: 8 }}>共 {list.length} 个文件{list.length >= 60000 ? "（已截断）" : ""}，不含 .gitignore 忽略的文件</div>}
    </Modal>
  );
}
