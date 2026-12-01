import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import type { ChatItem, Repo, Scope, SessionMeta, Settings, Workspace, WorktreeEntry } from "./types";
import { errMsg, samePath, uid } from "./util";

export type Selection = Scope | null;

/**
 * How the sidebar organises work: by workspaces (several repos' worktrees in
 * one folder) plus repos, or by each repository's own worktrees.
 */
export type Layout = "workspace" | "worktree";

export interface Toast {
  id: string;
  kind: "info" | "error" | "success";
  text: string;
}

interface State {
  loaded: boolean;
  repos: Repo[];
  workspaces: Workspace[];
  sessions: SessionMeta[];
  settings: Settings | null;
  selection: Selection;
  /** Active session per scope key. */
  activeSession: Record<string, string | undefined>;
  /** Loaded transcripts. */
  transcripts: Record<string, ChatItem[]>;
  toasts: Toast[];
  /** Bumped whenever git state may have changed, so views refetch. */
  gitTick: number;
  layout: Layout;
  /** `git worktree list` per repo id (loaded while worktrees are shown). */
  worktrees: Record<string, WorktreeEntry[]>;

  init: () => Promise<void>;
  refresh: () => Promise<void>;
  select: (s: Selection) => void;
  setActiveSession: (scope: Scope, id: string | undefined) => void;
  loadTranscript: (id: string) => Promise<void>;
  upsertSession: (m: SessionMeta) => void;
  removeSession: (id: string) => void;
  toast: (text: string, kind?: Toast["kind"]) => void;
  dismissToast: (id: string) => void;
  bumpGit: () => void;
  setSettings: (s: Settings) => void;
  setLayout: (l: Layout) => void;
  /** Reload the worktree lists of all repos, or of one. */
  loadWorktrees: (repoId?: string) => Promise<void>;
}

export const scopeKey = (s: Scope) => `${s.kind}:${s.id}`;

export const useStore = create<State>((set, get) => ({
  loaded: false,
  repos: [],
  workspaces: [],
  sessions: [],
  settings: null,
  selection: null,
  activeSession: {},
  transcripts: {},
  toasts: [],
  gitTick: 0,
  layout: localStorageGet("orion.layout") === "worktree" ? "worktree" : "workspace",
  worktrees: {},

  init: async () => {
    await get().refresh();
    const { repos, workspaces } = get();
    const saved = localStorageGet("orion.selection");
    let selection: Selection = null;
    if (saved) {
      try {
        const s = JSON.parse(saved) as Selection;
        if (
          s &&
          ((s.kind === "repo" && repos.some((r) => r.id === s.id)) ||
            (s.kind === "workspace" && workspaces.some((w) => w.id === s.id)) ||
            (s.kind === "worktree" && repos.length > 0))
        ) {
          selection = s;
        }
      } catch {
        /* ignore */
      }
    }
    if (!selection) {
      if (workspaces[0]) selection = { kind: "workspace", id: workspaces[0].id };
      else if (repos[0]) selection = { kind: "repo", id: repos[0].id };
    }
    set({ selection, loaded: true });

    listen<{ sessionId: string; item: ChatItem }>("session-item", (e) => {
      const { sessionId, item } = e.payload;
      const cur = get().transcripts[sessionId];
      if (!cur) return;
      const i = cur.findIndex((x) => x.id === item.id);
      const next = i >= 0 ? cur.map((x, j) => (j === i ? item : x)) : [...cur, item];
      set({ transcripts: { ...get().transcripts, [sessionId]: next } });
    });
    listen<SessionMeta>("session-meta", (e) => {
      const prev = get().sessions.find((s) => s.id === e.payload.id);
      get().upsertSession(e.payload);
      if (prev?.status === "running" && e.payload.status !== "running") get().bumpGit();
      else if (prev && prev.files.length !== e.payload.files.length) get().bumpGit();
    });
  },

  refresh: async () => {
    try {
      const snap = await api.snapshot();
      set({ repos: snap.repos, workspaces: snap.workspaces, sessions: snap.sessions, settings: snap.settings });
    } catch (e) {
      get().toast(errMsg(e), "error");
    }
  },

  select: (s) => {
    set({ selection: s });
    localStorageSet("orion.selection", JSON.stringify(s));
  },

  setActiveSession: (scope, id) => set({ activeSession: { ...get().activeSession, [scopeKey(scope)]: id } }),

  loadTranscript: async (id) => {
    try {
      const d = await api.sessionDetail(id);
      set({ transcripts: { ...get().transcripts, [id]: d.items } });
      get().upsertSession(d.meta);
    } catch (e) {
      get().toast(errMsg(e), "error");
    }
  },

  upsertSession: (m) => {
    const list = get().sessions;
    const i = list.findIndex((s) => s.id === m.id);
    set({ sessions: i >= 0 ? list.map((s, j) => (j === i ? m : s)) : [...list, m] });
  },

  removeSession: (id) => {
    const { [id]: _, ...rest } = get().transcripts;
    set({ sessions: get().sessions.filter((s) => s.id !== id), transcripts: rest });
  },

  toast: (text, kind = "info") => {
    const id = uid();
    set({ toasts: [...get().toasts, { id, kind, text }] });
    setTimeout(() => get().dismissToast(id), kind === "error" ? 8000 : 3500);
  },
  dismissToast: (id) => set({ toasts: get().toasts.filter((t) => t.id !== id) }),
  bumpGit: () => set({ gitTick: get().gitTick + 1 }),
  setSettings: (s) => set({ settings: s }),
  setLayout: (layout) => {
    set({ layout });
    localStorageSet("orion.layout", layout);
  },
  loadWorktrees: async (repoId) => {
    const targets = get().repos.filter((r) => !repoId || r.id === repoId);
    const lists = await Promise.all(targets.map((r) => api.worktreeList(r.path).catch(() => [] as WorktreeEntry[])));
    const live = new Set(get().repos.map((r) => r.id));
    const next = Object.fromEntries(Object.entries(get().worktrees).filter(([id]) => live.has(id)));
    targets.forEach((r, i) => (next[r.id] = lists[i]));
    set({ worktrees: next });
  },
}));

/** The imported repo a worktree belongs to, with its worktree entry, from the loaded lists. */
export function findWorktree(worktrees: Record<string, WorktreeEntry[]>, path: string): { repoId: string; entry: WorktreeEntry } | undefined {
  for (const [repoId, list] of Object.entries(worktrees)) {
    const entry = list.find((w) => samePath(w.path, path));
    if (entry) return { repoId, entry };
  }
  return undefined;
}

function localStorageGet(k: string): string | null {
  try {
    return localStorage.getItem(k);
  } catch {
    return null;
  }
}
function localStorageSet(k: string, v: string) {
  try {
    localStorage.setItem(k, v);
  } catch {
    /* ignore */
  }
}

/** Run an async action, toasting errors; returns undefined on failure. */
export async function run<T>(fn: () => Promise<T>, ok?: string): Promise<T | undefined> {
  try {
    const r = await fn();
    if (ok) useStore.getState().toast(ok, "success");
    return r;
  } catch (e) {
    useStore.getState().toast(errMsg(e), "error");
    return undefined;
  }
}
