import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import type { ChatItem, Repo, Scope, SessionMeta, Settings, ThemePref, Workspace, WorktreeEntry } from "./types";
import { normalizeTheme, setThemePref } from "./theme";
import { errMsg, normPath, samePath, uid } from "./util";

export type Selection = Scope | null;

export interface Toast {
  id: string;
  kind: "info" | "error" | "success";
  text: string;
}

interface State {
  loaded: boolean;
  botOpen: boolean;
  botDraft: string;
  showBot: () => void;
  hideBot: () => void;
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
  /** `git worktree list` per repo id, for the sidebar's 工作树 section and worktree views. */
  worktrees: Record<string, WorktreeEntry[]>;
  /** Pinned sidebar scopes (newest-pinned first), persisted in localStorage. */
  pinned: string[];

  init: () => Promise<void>;
  refresh: () => Promise<void>;
  select: (s: Selection) => void;
  togglePin: (s: Scope) => void;
  setActiveSession: (scope: Scope, id: string | undefined) => void;
  loadTranscript: (id: string) => Promise<void>;
  upsertSession: (m: SessionMeta) => void;
  removeSession: (id: string) => void;
  /** Clear a session's unread mark (its finished turn has been seen). */
  markRead: (id: string) => void;
  toast: (text: string, kind?: Toast["kind"]) => void;
  dismissToast: (id: string) => void;
  bumpGit: () => void;
  setSettings: (s: Settings) => void;
  /** Switch and persist the color theme preference ("system" | "light" | "dark"). */
  setTheme: (theme: ThemePref) => Promise<void>;
  /** Reload the worktree lists of all repos, or of one. */
  loadWorktrees: (repoId?: string) => Promise<void>;
}

const PINNED_KEY = "orion.pinnedScopes";

export const scopeKey = (s: Scope) => `${s.kind}:${s.id}`;

/** Stable key for pinned scopes; normalizes worktree paths so slashes never mismatch. */
export const pinKey = (s: Scope) => (s.kind === "worktree" ? `worktree:${normPath(s.id)}` : `${s.kind}:${s.id}`);

function loadPinned(): string[] {
  const raw = localStorageGet(PINNED_KEY);
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const seen = new Set<string>();
    const out: string[] = [];
    for (const v of parsed) {
      if (typeof v === "string" && !seen.has(v)) {
        seen.add(v);
        out.push(v);
      }
    }
    return out;
  } catch {
    return [];
  }
}

export const useStore = create<State>((set, get) => ({
  loaded: false,
  botOpen: false,
  botDraft: "",
  showBot: () => set({ botOpen: true }),
  hideBot: () => set({ botOpen: false }),
  repos: [],
  workspaces: [],
  sessions: [],
  settings: null,
  selection: null,
  activeSession: {},
  transcripts: {},
  toasts: [],
  gitTick: 0,
  worktrees: {},
  pinned: loadPinned(),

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
    listen<string>("bot-progress", (e) => {
      if (!get().botOpen) get().toast(e.payload);
    });
    listen("bot-inbox", () => {
      if (!get().botOpen) get().toast("Nova 收到新的私聊消息，可在「IM 接入」查看。");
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
      setThemePref(snap.settings.theme);
      set({ repos: snap.repos, workspaces: snap.workspaces, sessions: snap.sessions, settings: snap.settings });
    } catch (e) {
      get().toast(errMsg(e), "error");
    }
  },

  select: (s) => {
    set({ selection: s, botOpen: false });
    localStorageSet("orion.selection", JSON.stringify(s));
  },

  togglePin: (s) => {
    const k = pinKey(s);
    const cur = get().pinned;
    const next = cur.includes(k) ? cur.filter((x) => x !== k) : [k, ...cur];
    set({ pinned: next });
    localStorageSet(PINNED_KEY, JSON.stringify(next));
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

  markRead: (id) => {
    const m = get().sessions.find((s) => s.id === id);
    if (!m?.unread) return;
    get().upsertSession({ ...m, unread: false });
    api.sessionMarkRead(id).catch(() => {
      /* keep the local state; the mark comes back on the next snapshot */
    });
  },

  toast: (text, kind = "info") => {
    const id = uid();
    set({ toasts: [...get().toasts, { id, kind, text }] });
    setTimeout(() => get().dismissToast(id), kind === "error" ? 8000 : 3500);
  },
  dismissToast: (id) => set({ toasts: get().toasts.filter((t) => t.id !== id) }),
  bumpGit: () => set({ gitTick: get().gitTick + 1 }),
  setSettings: (s) => {
    setThemePref(s.theme);
    set({ settings: s });
  },
  setTheme: async (theme) => {
    const clean = normalizeTheme(theme);
    const prev = get().settings;
    setThemePref(clean);
    if (!prev) return;
    const next: Settings = { ...prev, theme: clean };
    set({ settings: next });
    try {
      const saved = await api.settingsUpdate(next);
      set({ settings: saved });
      setThemePref(saved.theme);
    } catch (e) {
      set({ settings: prev });
      setThemePref(prev.theme);
      get().toast(errMsg(e), "error");
    }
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

export function localStorageGet(k: string): string | null {
  try {
    return localStorage.getItem(k);
  } catch {
    return null;
  }
}
export function localStorageSet(k: string, v: string) {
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

/** Sessions of a scope whose finished turn has not been looked at yet. */
export function unreadIn(sessions: SessionMeta[], kind: Scope["kind"], id: string): number {
  return sessions.filter((s) => s.unread && s.status !== "running" && s.scope.kind === kind && (kind === "worktree" ? samePath(s.scope.id, id) : s.scope.id === id)).length;
}

/** Linked worktrees of a repo: everything except the directory the repo was imported from. */
export function linkedWorktrees(repo: Repo, list: WorktreeEntry[] | undefined): WorktreeEntry[] {
  return (list ?? []).filter((w) => !w.isRepoRoot && !samePath(w.path, repo.path));
}

/** Partition items so pinned ones appear first (in pinned order), keeping unpinned items in original order. */
export function sortPinned<T>(items: T[], pinned: string[], scopeOf: (item: T) => Scope): { items: T[]; pinnedCount: number } {
  if (pinned.length === 0 || items.length === 0) return { items, pinnedCount: 0 };
  const rank = new Map(pinned.map((k, i) => [k, i]));
  const top: { item: T; r: number }[] = [];
  const rest: T[] = [];
  for (const item of items) {
    const r = rank.get(pinKey(scopeOf(item)));
    if (r !== undefined) top.push({ item, r });
    else rest.push(item);
  }
  if (top.length === 0) return { items, pinnedCount: 0 };
  top.sort((a, b) => a.r - b.r);
  return { items: [...top.map((x) => x.item), ...rest], pinnedCount: top.length };
}

