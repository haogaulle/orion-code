import { create } from "zustand";
import { Text, type EditorState } from "@codemirror/state";
import { api } from "./api";
import { findWorktree, useStore } from "./store";
import type { FileContent, Scope, Workspace, WorkspaceItem, WorktreeEntry } from "./types";
import { effectiveWorkDir, errMsg, normPath, relTo, uid, workDirLabels } from "./util";
import { confirmDialog } from "../components/Dialogs";

/** One file open in the editor of a repository / workspace. */
export interface OpenFile {
  rel: string;
  status: "loading" | "ready" | "error";
  error?: string;
  kind?: FileContent["kind"];
  dataUrl?: string | null;
  encoding: string;
  eol: "\n" | "\r\n";
  size: number;
  /** Modification time on disk when last loaded / saved. */
  mtime: number;
  dirty: boolean;
  /** Preview tab (single click): replaced by the next file opened unless edited or pinned. */
  preview: boolean;
  /** The file changed or vanished on disk while it had unsaved edits. */
  external?: "changed" | "deleted";
  saving?: boolean;
  /** Bumped when the content is replaced from disk, so the editor remounts. */
  version: number;
  /** Bumped to ask the editor to jump to `Buffer.reveal`. */
  reveal?: number;
}

/** Lines (1-based) to select and scroll into view. */
export interface RevealTarget {
  line: number;
  endLine?: number;
  col?: number;
}

export interface ScopeFiles {
  root: string;
  /** Mount signature for virtual multi-dir roots; changing it resets cached buffers/tabs cleanly. */
  sig?: string;
  open: OpenFile[];
  active: string | null;
  /** Expanded folders (relative paths, "" is the root). */
  expanded: string[];
  /** Bumped to ask the repo/workspace view to show its Files tab. */
  showReq: number;
}

/**
 * Editor contents live outside React and zustand so they survive tab and view switches.
 * The same object follows a file when it is renamed.
 */
export interface Buffer {
  id: string;
  /** Contents as last loaded from / saved to disk. */
  saved: Text;
  state?: EditorState;
  scroll?: number;
  cursor?: number;
  /** Name of the language loaded into `state`. */
  lang?: string;
  /** Pending jump, consumed by the editor. */
  reveal?: RevealTarget;
  onDirty?: (dirty: boolean) => void;
  onCursor?: (line: number, col: number, selected: number) => void;
}

const buffers = new Map<string, Buffer>();
/** Jumps asked for while the file was still loading. */
const pendingReveal = new Map<string, RevealTarget>();
const bkey = (key: string, rel: string) => `${key}\u0000${rel}`;
export const getBuffer = (key: string, rel: string) => buffers.get(bkey(key, rel));

const splitLines = (s: string) => s.split(/\r\n|\r|\n/);
const MAX_RESTORE = 15;

interface Persisted {
  open: string[];
  active: string | null;
  expanded: string[];
}
const storeKey = (key: string) => `files.${key}`;
function loadPersisted(key: string): Persisted | null {
  try {
    const raw = localStorage.getItem(storeKey(key));
    return raw ? (JSON.parse(raw) as Persisted) : null;
  } catch {
    return null;
  }
}

interface FilesState {
  scopes: Record<string, ScopeFiles>;
  ensure: (key: string, root: string, sig?: string) => ScopeFiles;
  openFile: (key: string, root: string, rel: string, opts?: { pin?: boolean; show?: boolean; reveal?: RevealTarget }) => void;
  activate: (key: string, rel: string) => void;
  pin: (key: string, rel: string) => void;
  closeFile: (key: string, rel: string) => void;
  setDirty: (key: string, rel: string, dirty: boolean) => void;
  save: (key: string, rel: string, force?: boolean) => Promise<boolean>;
  reload: (key: string, rel: string) => Promise<void>;
  checkExternal: (key: string) => Promise<void>;
  toggleDir: (key: string, rel: string, open?: boolean) => void;
  setExpanded: (key: string, expanded: string[]) => void;
  /** Keep open tabs and expanded folders in step with a rename / move on disk. */
  moved: (key: string, from: string, to: string) => void;
  /** Close tabs of a deleted file or folder. */
  removed: (key: string, rel: string) => void;
  dropScope: (key: string) => void;
}

const under = (rel: string, dir: string) => rel === dir || rel.startsWith(dir + "/");
const checking = new Set<string>();

export const useFiles = create<FilesState>((set, get) => {
  const patchScope = (key: string, fn: (s: ScopeFiles) => Partial<ScopeFiles>) => {
    const s = get().scopes[key];
    if (s) set({ scopes: { ...get().scopes, [key]: { ...s, ...fn(s) } } });
  };
  const patchFile = (key: string, rel: string, p: Partial<OpenFile>) =>
    patchScope(key, (s) => ({ open: s.open.map((f) => (f.rel === rel ? { ...f, ...p } : f)) }));
  const file = (key: string, rel: string) => get().scopes[key]?.open.find((f) => f.rel === rel);

  const load = async (key: string, rel: string, keepView = false) => {
    const root = get().scopes[key]?.root;
    if (!root) return;
    try {
      const c = await api.fsRead(root, rel);
      if (!file(key, rel)) return; // closed meanwhile
      const p: Partial<OpenFile> = { status: "ready", error: undefined, kind: c.kind, dataUrl: c.dataUrl, encoding: c.encoding, size: c.size, mtime: c.mtime, dirty: false, external: undefined };
      if (c.kind === "text") {
        const text = c.text ?? "";
        const old = buffers.get(bkey(key, rel));
        const buf: Buffer = { id: old?.id ?? uid(), saved: Text.of(splitLines(text)), onDirty: old?.onDirty, onCursor: old?.onCursor };
        if (keepView && old?.state) {
          buf.cursor = Math.min(old.state.selection.main.head, buf.saved.length);
          buf.scroll = old.scroll;
        }
        const pend = pendingReveal.get(bkey(key, rel));
        if (pend) {
          pendingReveal.delete(bkey(key, rel));
          buf.reveal = pend;
          buf.scroll = undefined;
          p.reveal = (file(key, rel)?.reveal ?? 0) + 1;
        }
        buffers.set(bkey(key, rel), buf);
        p.eol = text.includes("\r\n") ? "\r\n" : "\n";
      }
      patchFile(key, rel, { ...p, version: (file(key, rel)?.version ?? 0) + 1 });
    } catch (e) {
      patchFile(key, rel, { status: "error", error: errMsg(e) });
    }
  };

  const newFile = (rel: string, preview: boolean): OpenFile => ({ rel, status: "loading", encoding: "utf-8", eol: "\n", size: 0, mtime: 0, dirty: false, preview, version: 0 });

  return {
    scopes: {},

    ensure: (key, root, sig) => {
      const cur = get().scopes[key];
      if (cur && cur.root === root && (sig === undefined || (cur.sig ?? "") === sig)) return cur;
      if (cur) {
        for (const k of [...buffers.keys()]) if (k.startsWith(key + "\u0000")) buffers.delete(k);
        for (const k of [...pendingReveal.keys()]) if (k.startsWith(key + "\u0000")) pendingReveal.delete(k);
      }
      const saved = cur ? null : loadPersisted(key);
      const open = (saved?.open ?? []).slice(0, MAX_RESTORE).map((rel) => newFile(rel, false));
      const s: ScopeFiles = {
        root,
        sig: sig ?? cur?.sig,
        open,
        active: saved?.active && open.some((f) => f.rel === saved.active) ? saved.active : open[0]?.rel ?? null,
        expanded: saved?.expanded ?? [],
        showReq: cur?.showReq ?? 0,
      };
      set({ scopes: { ...get().scopes, [key]: s } });
      // Restored tabs whose files are gone are dropped quietly.
      for (const f of open) load(key, f.rel).then(() => file(key, f.rel)?.status === "error" && get().closeFile(key, f.rel));
      return s;
    },

    openFile: (key, root, rel, opts = {}) => {
      const s = get().ensure(key, root);
      const showReq = s.showReq + (opts.show ? 1 : 0);
      const ex = s.open.find((f) => f.rel === rel);
      if (ex) {
        let reveal = ex.reveal;
        const buf = buffers.get(bkey(key, rel));
        if (opts.reveal && ex.status === "ready" && buf) {
          buf.reveal = opts.reveal;
          reveal = (reveal ?? 0) + 1;
        } else if (opts.reveal) pendingReveal.set(bkey(key, rel), opts.reveal);
        patchScope(key, (s) => ({
          active: rel,
          showReq,
          open: s.open.map((f) => (f.rel === rel ? { ...f, reveal, preview: opts.pin ? false : f.preview } : f)),
        }));
        if (ex.status === "error") load(key, rel);
        return;
      }
      if (opts.reveal) pendingReveal.set(bkey(key, rel), opts.reveal);
      const nf = newFile(rel, !opts.pin);
      let open = [...s.open];
      // A clean preview tab is reused for the next file, as in VS Code.
      const pi = open.findIndex((f) => f.preview && !f.dirty);
      if (pi >= 0) {
        buffers.delete(bkey(key, open[pi].rel));
        open[pi] = nf;
      } else {
        const ai = open.findIndex((f) => f.rel === s.active);
        open.splice(ai >= 0 ? ai + 1 : open.length, 0, nf);
      }
      patchScope(key, () => ({ open, active: rel, showReq }));
      load(key, rel);
    },

    activate: (key, rel) => patchScope(key, () => ({ active: rel })),
    pin: (key, rel) => patchFile(key, rel, { preview: false }),

    closeFile: (key, rel) => {
      buffers.delete(bkey(key, rel));
      pendingReveal.delete(bkey(key, rel));
      patchScope(key, (s) => {
        const i = s.open.findIndex((f) => f.rel === rel);
        const open = s.open.filter((f) => f.rel !== rel);
        const active = s.active === rel ? open[Math.min(i, open.length - 1)]?.rel ?? null : s.active;
        return { open, active };
      });
    },

    setDirty: (key, rel, dirty) => {
      const f = file(key, rel);
      if (f && f.dirty !== dirty) patchFile(key, rel, dirty ? { dirty, preview: false } : { dirty });
    },

    save: async (key, rel, force = false) => {
      const s = get().scopes[key];
      const f = file(key, rel);
      const buf = buffers.get(bkey(key, rel));
      if (!s || !f || f.kind !== "text" || !buf || f.saving) return false;
      const doc = buf.state?.doc ?? buf.saved;
      patchFile(key, rel, { saving: true });
      try {
        // A file deleted on disk is simply written again.
        const expected = f.external === "deleted" ? null : f.mtime;
        const mtime = await api.fsWrite(s.root, rel, doc.sliceString(0, doc.length, f.eol), f.encoding, expected, force);
        buf.saved = doc;
        const nowDirty = buf.state ? !buf.state.doc.eq(doc) : false;
        patchFile(key, rel, { saving: false, mtime, size: doc.length, dirty: nowDirty, external: undefined, preview: false });
        useStore.getState().bumpGit();
        return true;
      } catch (e) {
        patchFile(key, rel, { saving: false });
        const msg = errMsg(e);
        if (!msg.startsWith("CONFLICT")) {
          useStore.getState().toast(`保存失败：${msg}`, "error");
          return false;
        }
        const r = await confirmDialog({
          title: "文件已在磁盘上被修改",
          message: `「${rel}」打开后已被其他程序（例如 AI 会话）修改。\n覆盖会丢弃磁盘上的这些修改；重新加载会丢弃你在编辑器中未保存的修改。`,
          okText: "覆盖",
          danger: true,
          altText: "重新加载",
        });
        if (r.ok) return get().save(key, rel, true);
        if (r.alt) await get().reload(key, rel);
        return false;
      }
    },

    reload: async (key, rel) => {
      patchFile(key, rel, { external: undefined });
      await load(key, rel, true);
    },

    checkExternal: async (key) => {
      const s = get().scopes[key];
      if (!s || checking.has(key)) return;
      const files = s.open.filter((f) => f.status === "ready" && (f.kind === "text" || f.kind === "image") && !f.saving);
      if (!files.length) return;
      checking.add(key);
      try {
        const times = await api.fsStat(s.root, files.map((f) => f.rel));
        files.forEach((f, i) => {
          const cur = file(key, f.rel);
          if (!cur || cur.saving || cur.mtime !== f.mtime) return; // changed while we asked
          const t = times[i];
          if (t === null) {
            if (cur.external !== "deleted") patchFile(key, f.rel, { external: "deleted" });
          } else if (t !== cur.mtime) {
            if (cur.dirty) {
              if (cur.external !== "changed") patchFile(key, f.rel, { external: "changed" });
            } else {
              load(key, f.rel, true);
            }
          } else if (cur.external === "deleted") {
            patchFile(key, f.rel, { external: undefined });
          }
        });
      } catch {
        /* root gone; the view shows that */
      } finally {
        checking.delete(key);
      }
    },

    toggleDir: (key, rel, open) =>
      patchScope(key, (s) => {
        const has = s.expanded.includes(rel);
        const want = open ?? !has;
        if (want === has) return {};
        return { expanded: want ? [...s.expanded, rel] : s.expanded.filter((d) => d !== rel) };
      }),
    setExpanded: (key, expanded) => patchScope(key, () => ({ expanded })),

    moved: (key, from, to) => {
      const map = (rel: string) => (under(rel, from) ? to + rel.slice(from.length) : rel);
      const s = get().scopes[key];
      if (!s) return;
      for (const f of s.open) {
        if (!under(f.rel, from)) continue;
        const b = buffers.get(bkey(key, f.rel));
        buffers.delete(bkey(key, f.rel));
        if (b) buffers.set(bkey(key, map(f.rel)), b);
      }
      patchScope(key, (s) => ({
        open: s.open.map((f) => (under(f.rel, from) ? { ...f, rel: map(f.rel) } : f)),
        active: s.active && map(s.active),
        expanded: s.expanded.map(map),
      }));
    },

    removed: (key, rel) => {
      const s = get().scopes[key];
      if (!s) return;
      for (const f of s.open) if (under(f.rel, rel)) get().closeFile(key, f.rel);
      patchScope(key, (s) => ({ expanded: s.expanded.filter((d) => !under(d, rel)) }));
    },

    dropScope: (key) => {
      for (const k of [...buffers.keys()]) if (k.startsWith(key + "\u0000")) buffers.delete(k);
      const { [key]: _, ...rest } = get().scopes;
      set({ scopes: rest });
      try {
        localStorage.removeItem(storeKey(key));
      } catch {
        /* ignore */
      }
    },
  };
});

// Remember open tabs and expanded folders across restarts (preview tabs are not kept).
let persistTimer: ReturnType<typeof setTimeout> | undefined;
useFiles.subscribe((st) => {
  clearTimeout(persistTimer);
  persistTimer = setTimeout(() => {
    for (const [key, s] of Object.entries(st.scopes)) {
      const p: Persisted = { open: s.open.filter((f) => !f.preview).map((f) => f.rel), active: s.active, expanded: s.expanded };
      try {
        localStorage.setItem(storeKey(key), JSON.stringify(p));
      } catch {
        /* ignore */
      }
    }
  }, 400);
});

export const dirtyCount = (s?: ScopeFiles) => s?.open.filter((f) => f.dirty).length ?? 0;

/**
 * Root of a workspace's file tree. A workspace's members stay wherever they are on disk, so
 * its tree is virtual: each mounted working directory shows as a top-level folder.
 */
export const wsRoot = (id: string) => `orion-ws:${id}`;
export const wtRoot = (path: string) => `orion-wt:${normPath(path)}`;
const wsOf = (root: string) => (root.startsWith("orion-ws:") ? useStore.getState().workspaces.find((w) => w.id === root.slice(9)) : undefined);
const wtOf = (root: string) => (root.startsWith("orion-wt:") ? findWorktree(useStore.getState().worktrees, root.slice(9))?.entry : undefined);
export const isWsRoot = (root: string) => root.startsWith("orion-ws:");
export const isWtRoot = (root: string) => root.startsWith("orion-wt:");
export const isVirtualRoot = (root: string) => isWsRoot(root) || isWtRoot(root);

export interface WorktreeMount {
  name: string;
  rel: string;
  path: string;
}

/** Valid (existing) configured working directories of a worktree, with unique mount folder names. */
export function validWorkDirs(wt: WorktreeEntry): string[] {
  const missing = new Set(wt.missingWorkDirs ?? []);
  return (wt.workDirs ?? []).filter((d) => !missing.has(d));
}

/** Mounted top-level folders of a multi-workdir worktree; matches backend `worktrees::mounts`. */
export function worktreeMounts(wt: WorktreeEntry): WorktreeMount[] {
  const valid = validWorkDirs(wt);
  const labels = workDirLabels(valid);
  return labels.map((name, i) => ({ name, rel: valid[i], path: effectiveWorkDir(wt.path, valid[i]) }));
}

export interface WorkspaceMount {
  name: string;
  path: string;
  rel: string | null;
  item: WorkspaceItem;
}

/** Mounted top-level folders of a workspace; matches backend `workspace::mount_entries`. */
export function workspaceMounts(ws: Workspace): WorkspaceMount[] {
  const used: string[] = [];
  const alloc = (base: string) => {
    let name = base;
    if (used.some((u) => u.toLowerCase() === name.toLowerCase())) {
      let n = 2;
      while (used.some((u) => u.toLowerCase() === `${base}-${n}`.toLowerCase())) n++;
      name = `${base}-${n}`;
    }
    used.push(name);
    return name;
  };
  const out: WorkspaceMount[] = [];
  for (const item of ws.items) {
    const dirs = (item.workDirs ?? []).filter((d) => d.trim().length > 0);
    if (dirs.length === 0) {
      out.push({ name: alloc(item.name), path: normPath(item.path), rel: null, item });
    } else if (dirs.length === 1) {
      out.push({ name: alloc(item.name), path: effectiveWorkDir(item.path, dirs[0]), rel: dirs[0], item });
    } else {
      const labels = workDirLabels(dirs);
      for (let i = 0; i < dirs.length; i++) {
        out.push({ name: alloc(`${item.name}-${labels[i]}`), path: effectiveWorkDir(item.path, dirs[i]), rel: dirs[i], item });
      }
    }
  }
  return out;
}

/** Root of the file tree of a repository / workspace / worktree scope. */
export function scopeRoot(scope: Scope): string | undefined {
  const st = useStore.getState();
  if (scope.kind === "worktree") {
    const found = findWorktree(st.worktrees, scope.id);
    if (!found) return normPath(scope.id);
    const valid = validWorkDirs(found.entry);
    if (valid.length >= 2) return wtRoot(found.entry.path);
    if (valid.length === 1) return effectiveWorkDir(found.entry.path, valid[0]);
    return normPath(found.entry.path);
  }
  if (scope.kind === "workspace") return st.workspaces.some((w) => w.id === scope.id) ? wsRoot(scope.id) : undefined;
  return st.repos.find((r) => r.id === scope.id)?.path;
}

function joinDir(dir: string, rel: string): string {
  if (!rel) return dir;
  const sep = dir.includes("\\") ? "\\" : "/";
  return dir.replace(/[\\/]+$/, "") + sep + (sep === "\\" ? rel.replace(/\//g, "\\") : rel);
}

/** Absolute path of `rel` in the tree at `root`, with the separator style of the folder it is in. */
export function joinPath(root: string, rel: string): string {
  const ws = wsOf(root);
  if (ws) {
    const i = rel.indexOf("/");
    const [name, rest] = i < 0 ? [rel, ""] : [rel.slice(0, i), rel.slice(i + 1)];
    const m = workspaceMounts(ws).find((x) => x.name === name);
    // The tree's own root (and anything that is no mount) stands for the workspace folder.
    return m ? joinDir(m.path, rest) : ws.path;
  }
  const wt = wtOf(root);
  if (wt) {
    const i = rel.indexOf("/");
    const [name, rest] = i < 0 ? [rel, ""] : [rel.slice(0, i), rel.slice(i + 1)];
    const m = worktreeMounts(wt).find((x) => x.name === name);
    return m ? joinDir(m.path, rest) : wt.path;
  }
  return joinDir(root, rel);
}

function relFromMounts(mounts: { name: string; path: string }[], abs: string): string | null {
  // The deepest mount wins (a selected subdir or worktree may sit inside another).
  let best: { name: string; rel: string; len: number } | null = null;
  for (const m of mounts) {
    const r = relTo(m.path, abs);
    if (r !== null && (!best || m.path.length > best.len)) best = { name: m.name, rel: r, len: m.path.length };
  }
  return best ? (best.rel ? `${best.name}/${best.rel}` : best.name) : null;
}

/** Path in the tree at `root` of the absolute path `abs`, or null if it is not in the tree. */
export function relOf(root: string, abs: string): string | null {
  const ws = wsOf(root);
  if (ws) return relFromMounts(workspaceMounts(ws), abs);
  const wt = wtOf(root);
  if (wt) return relFromMounts(worktreeMounts(wt), abs);
  return relTo(root, abs);
}

export function parentRel(rel: string): string {
  const i = rel.lastIndexOf("/");
  return i < 0 ? "" : rel.slice(0, i);
}
