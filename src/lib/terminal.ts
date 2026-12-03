// Integrated terminals.
//
// Each pane owns one xterm.js instance bound to a pseudo-terminal on the Rust
// side. The xterm instances live in a module-level registry rather than in React
// state, so switching tabs, repositories or rearranging splits only moves the
// terminal's DOM node; the shell keeps running and its scrollback is kept.
//
// Layout per scope (repository or workspace): several tabs, each a binary tree
// of splits whose leaves are panes.

import { create } from "zustand";
import { Channel } from "@tauri-apps/api/core";
import { Terminal, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { api } from "./api";
import { useStore } from "./store";
import type { TermEvent } from "./types";
import { errMsg, uid } from "./util";

export type SplitDir = "row" | "col"; // row: side by side, col: stacked
export type Direction = "left" | "right" | "up" | "down";

export type TermNode =
  | { kind: "pane"; id: string }
  | { kind: "split"; id: string; dir: SplitDir; ratio: number; a: TermNode; b: TermNode };

export interface TermTab {
  id: string;
  root: TermNode;
  /** Pane that receives keyboard input. */
  focus: string;
  /** Pane shown alone (maximised), if any. */
  zoom: string | null;
}

export interface ScopeTerms {
  tabs: TermTab[];
  active: string | null;
}

export interface PaneMeta {
  scope: string;
  cwd: string;
  /** Short name of the folder the terminal was opened in. */
  label: string;
  /** Title set by the shell (OSC 0/2), if any. */
  title: string;
  /** Command this pane runs instead of an interactive shell (a run configuration). */
  run?: string;
  /** Identifies the run configuration (and folder) the pane runs. */
  runKey?: string;
  /** Run state: "running" until the command exits, "stopping" while a stop is under way. */
  runState?: "running" | "stopping" | "done";
  /** A shell pane whose process ended (or failed to start) and waits for a key to close. */
  exited?: boolean;
}

/** What a run configuration needs to start in a terminal. */
export interface RunSpec {
  /** Folder to run in. */
  cwd: string;
  /** Tab label, e.g. the configuration's name. */
  label: string;
  command: string;
  /** Identifies the configuration and folder, to find its running pane. */
  key: string;
}

export const isMac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);
export const isWindows = /Win/.test(navigator.platform || navigator.userAgent);

// ---------------------------------------------------------------- tree helpers

function panesOf(n: TermNode): string[] {
  return n.kind === "pane" ? [n.id] : [...panesOf(n.a), ...panesOf(n.b)];
}

function mapNode(n: TermNode, id: string, f: (n: TermNode) => TermNode): TermNode {
  if (n.id === id) return f(n);
  if (n.kind === "pane") return n;
  return { ...n, a: mapNode(n.a, id, f), b: mapNode(n.b, id, f) };
}

/** Remove a pane; its sibling takes the parent split's place. Null when the tree becomes empty. */
function removePane(n: TermNode, id: string): TermNode | null {
  if (n.kind === "pane") return n.id === id ? null : n;
  const a = removePane(n.a, id);
  const b = removePane(n.b, id);
  if (!a) return b;
  if (!b) return a;
  return a === n.a && b === n.b ? n : { ...n, a, b };
}

/** Splits from the root down to the pane, with which side the pane is on. */
function pathTo(n: TermNode, id: string): { split: Extract<TermNode, { kind: "split" }>; side: "a" | "b" }[] | null {
  if (n.kind === "pane") return n.id === id ? [] : null;
  const inA = pathTo(n.a, id);
  if (inA) return [{ split: n, side: "a" }, ...inA];
  const inB = pathTo(n.b, id);
  if (inB) return [{ split: n, side: "b" }, ...inB];
  return null;
}

// ---------------------------------------------------------------- layout store

interface TermState {
  scopes: Record<string, ScopeTerms>;
  meta: Record<string, PaneMeta>;
  /** Bumped when something asks a scope's view to show its terminal. */
  showReq: Record<string, number>;

  newTab: (scope: string, cwd: string, label?: string) => void;
  /** Open a new tab that runs a command, and show the terminal. */
  runTab: (scope: string, spec: RunSpec) => void;
  /** Stop `paneId`'s command (if running) and start it again in the same tab position. */
  rerun: (paneId: string) => Promise<void>;
  /** Stop a run pane's command: Ctrl+C, then kill its process tree; the pane stays open. */
  stopRun: (paneId: string) => Promise<void>;
  setRunState: (paneId: string, state: PaneMeta["runState"]) => void;
  split: (scope: string, dir: SplitDir) => void;
  closePane: (paneId: string) => void;
  closeTab: (scope: string, tabId: string) => void;
  setActive: (scope: string, tabId: string) => void;
  cycleTab: (scope: string, delta: number) => void;
  setFocus: (paneId: string) => void;
  moveFocus: (scope: string, d: Direction) => void;
  setRatio: (scope: string, tabId: string, splitId: string, ratio: number) => void;
  resizeFocused: (scope: string, d: Direction) => void;
  toggleZoom: (scope: string) => void;
  setTitle: (paneId: string, title: string) => void;
  /** Mark a shell pane as ended. */
  setExited: (paneId: string) => void;
  /** Ask a scope's view to show its terminal (also when the view mounts later). */
  reveal: (scope: string) => void;
  /** Make a pane the visible, focused one of its scope's terminal, and show that terminal. */
  showPane: (paneId: string) => void;
  /** Close every terminal of a scope. */
  closeScope: (scope: string) => void;
  /** Close every terminal of a repository / workspace that no longer exists. */
  dropScope: (scope: string) => void;
}

const baseName = (p: string) => p.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || p;

export const useTerms = create<TermState>((set, get) => {
  const patchScope = (scope: string, f: (s: ScopeTerms) => ScopeTerms) =>
    set((st) => ({ scopes: { ...st.scopes, [scope]: f(st.scopes[scope] ?? { tabs: [], active: null }) } }));
  const patchTab = (scope: string, tabId: string, f: (t: TermTab) => TermTab) =>
    patchScope(scope, (s) => ({ ...s, tabs: s.tabs.map((t) => (t.id === tabId ? f(t) : t)) }));
  const activeTab = (scope: string) => {
    const s = get().scopes[scope];
    return s?.tabs.find((t) => t.id === s.active);
  };
  const addPane = (scope: string, cwd: string, label?: string, run?: { command: string; key: string }) => {
    const id = uid();
    const r: Partial<PaneMeta> = run ? { run: run.command, runKey: run.key, runState: "running" } : {};
    set((st) => ({ meta: { ...st.meta, [id]: { scope, cwd, label: label || baseName(cwd), title: "", ...r } } }));
    focusSoon(id);
    return id;
  };
  const addTab = (scope: string, pane: string, at?: number) => {
    const tab: TermTab = { id: uid(), root: { kind: "pane", id: pane }, focus: pane, zoom: null };
    patchScope(scope, (s) => {
      const tabs = [...s.tabs];
      tabs.splice(at ?? tabs.length, 0, tab);
      return { tabs, active: tab.id };
    });
  };
  const reveal = (scope: string) => set((st) => ({ showReq: { ...st.showReq, [scope]: (st.showReq[scope] ?? 0) + 1 } }));

  return {
    scopes: {},
    meta: {},
    showReq: {},

    newTab: (scope, cwd, label) => addTab(scope, addPane(scope, cwd, label)),

    runTab: (scope, spec) => {
      addTab(scope, addPane(scope, spec.cwd, spec.label, { command: spec.command, key: spec.key }));
      reveal(scope);
    },

    rerun: async (paneId) => {
      const m = get().meta[paneId];
      if (!m?.run) return;
      if (m.runState !== "done") await get().stopRun(paneId);
      // Look the tab up again: it may have moved while the command was stopping.
      const s = get().scopes[m.scope];
      const at = s?.tabs.findIndex((t) => panesOf(t.root).includes(paneId)) ?? -1;
      if (at >= 0) get().closeTab(m.scope, s!.tabs[at].id);
      addTab(m.scope, addPane(m.scope, m.cwd, m.label, { command: m.run, key: m.runKey ?? "" }), at >= 0 ? at : undefined);
      reveal(m.scope);
    },

    stopRun: async (paneId) => {
      const m = get().meta[paneId];
      if (!m?.run || m.runState !== "running") return;
      const p = rt.get(paneId);
      if (!p?.started || p.exited) return get().setRunState(paneId, "done");
      get().setRunState(paneId, "stopping");
      p.stopped = true;
      try {
        await api.termStop(paneId);
      } catch {
        /* already gone */
      }
    },

    setRunState: (paneId, runState) =>
      set((st) => (st.meta[paneId] ? { meta: { ...st.meta, [paneId]: { ...st.meta[paneId], runState } } } : {})),

    split: (scope, dir) => {
      const tab = activeTab(scope);
      if (!tab) return;
      const from = get().meta[tab.focus];
      const pane = addPane(scope, from?.cwd ?? "", from?.run ? undefined : from?.label);
      patchTab(scope, tab.id, (t) => ({
        ...t,
        zoom: null,
        focus: pane,
        root: mapNode(t.root, t.focus, (n) => ({ kind: "split", id: uid(), dir, ratio: 0.5, a: n, b: { kind: "pane", id: pane } })),
      }));
    },

    closePane: (paneId) => {
      const m = get().meta[paneId];
      disposePane(paneId);
      if (!m) return;
      const s = get().scopes[m.scope];
      const tab = s?.tabs.find((t) => panesOf(t.root).includes(paneId));
      set((st) => {
        const meta = { ...st.meta };
        delete meta[paneId];
        return { meta };
      });
      if (!s || !tab) return;
      const root = removePane(tab.root, paneId);
      if (!root) {
        const idx = s.tabs.indexOf(tab);
        const tabs = s.tabs.filter((t) => t !== tab);
        const active = s.active === tab.id ? tabs[Math.min(idx, tabs.length - 1)]?.id ?? null : s.active;
        patchScope(m.scope, () => ({ tabs, active }));
        const next = tabs.find((t) => t.id === active);
        if (next) focusSoon(next.focus);
        return;
      }
      const panes = panesOf(root);
      // Focus the pane that took the closed one's place.
      const focus = tab.focus === paneId ? panes[0] : tab.focus;
      patchTab(m.scope, tab.id, (t) => ({ ...t, root, focus, zoom: t.zoom === paneId ? null : t.zoom }));
      focusSoon(focus);
    },

    closeTab: (scope, tabId) => {
      const tab = get().scopes[scope]?.tabs.find((t) => t.id === tabId);
      if (!tab) return;
      for (const p of panesOf(tab.root)) get().closePane(p);
    },

    setActive: (scope, tabId) => {
      patchScope(scope, (s) => ({ ...s, active: tabId }));
      const tab = activeTab(scope);
      if (tab) focusSoon(tab.focus);
    },

    cycleTab: (scope, delta) => {
      const s = get().scopes[scope];
      if (!s || s.tabs.length < 2) return;
      const i = s.tabs.findIndex((t) => t.id === s.active);
      get().setActive(scope, s.tabs[(i + delta + s.tabs.length) % s.tabs.length].id);
    },

    setFocus: (paneId) => {
      const m = get().meta[paneId];
      if (!m) return;
      const tab = get().scopes[m.scope]?.tabs.find((t) => panesOf(t.root).includes(paneId));
      if (tab && tab.focus !== paneId) patchTab(m.scope, tab.id, (t) => ({ ...t, focus: paneId }));
    },

    moveFocus: (scope, d) => {
      const tab = activeTab(scope);
      if (!tab || tab.zoom) return;
      const els = Array.from(document.querySelectorAll<HTMLElement>(`[data-term-tab="${tab.id}"] [data-pane-id]`));
      const cur = els.find((e) => e.dataset.paneId === tab.focus)?.getBoundingClientRect();
      if (!cur) return;
      let best: { id: string; dist: number } | null = null;
      for (const el of els) {
        const id = el.dataset.paneId!;
        if (id === tab.focus) continue;
        const r = el.getBoundingClientRect();
        const horizontal = d === "left" || d === "right";
        const ahead =
          d === "left" ? r.right <= cur.left + 2 : d === "right" ? r.left >= cur.right - 2 : d === "up" ? r.bottom <= cur.top + 2 : r.top >= cur.bottom - 2;
        const overlap = horizontal ? Math.min(r.bottom, cur.bottom) - Math.max(r.top, cur.top) : Math.min(r.right, cur.right) - Math.max(r.left, cur.left);
        if (!ahead || overlap <= 0) continue;
        const dist = horizontal ? Math.abs((d === "left" ? cur.left - r.right : r.left - cur.right)) : Math.abs(d === "up" ? cur.top - r.bottom : r.top - cur.bottom);
        // Prefer the closest pane, then the one most aligned with the current pane.
        const score = dist * 10000 - overlap;
        if (!best || score < best.dist) best = { id, dist: score };
      }
      if (best) {
        get().setFocus(best.id);
        focusSoon(best.id);
      }
    },

    setRatio: (scope, tabId, splitId, ratio) =>
      patchTab(scope, tabId, (t) => ({
        ...t,
        root: mapNode(t.root, splitId, (n) => (n.kind === "split" ? { ...n, ratio: Math.min(0.9, Math.max(0.1, ratio)) } : n)),
      })),

    resizeFocused: (scope, d) => {
      const tab = activeTab(scope);
      if (!tab || tab.zoom) return;
      const dir: SplitDir = d === "left" || d === "right" ? "row" : "col";
      const path = pathTo(tab.root, tab.focus) ?? [];
      const hit = [...path].reverse().find((p) => p.split.dir === dir);
      if (!hit) return;
      const step = d === "right" || d === "down" ? 0.05 : -0.05;
      get().setRatio(scope, tab.id, hit.split.id, hit.split.ratio + step);
    },

    toggleZoom: (scope) => {
      const tab = activeTab(scope);
      if (!tab) return;
      if (!tab.zoom && tab.root.kind === "pane") return;
      patchTab(scope, tab.id, (t) => ({ ...t, zoom: t.zoom ? null : t.focus }));
      focusSoon(tab.focus);
    },

    setTitle: (paneId, title) =>
      set((st) => (st.meta[paneId] ? { meta: { ...st.meta, [paneId]: { ...st.meta[paneId], title } } } : {})),

    setExited: (paneId) =>
      set((st) => (st.meta[paneId] ? { meta: { ...st.meta, [paneId]: { ...st.meta[paneId], exited: true } } } : {})),

    reveal,

    showPane: (paneId) => {
      const m = get().meta[paneId];
      if (!m) return;
      const tab = get().scopes[m.scope]?.tabs.find((t) => panesOf(t.root).includes(paneId));
      if (!tab) return;
      patchScope(m.scope, (s) => ({ ...s, active: tab.id }));
      patchTab(m.scope, tab.id, (t) => ({ ...t, focus: paneId, zoom: t.zoom && t.zoom !== paneId ? null : t.zoom }));
      focusSoon(paneId);
      reveal(m.scope);
    },

    closeScope: (scope) => {
      for (const t of get().scopes[scope]?.tabs ?? []) get().closeTab(scope, t.id);
    },

    dropScope: (scope) => {
      const s = get().scopes[scope];
      if (!s) return;
      for (const t of s.tabs) for (const p of panesOf(t.root)) disposePane(p);
      set((st) => {
        const scopes = { ...st.scopes };
        delete scopes[scope];
        const meta = Object.fromEntries(Object.entries(st.meta).filter(([, m]) => m.scope !== scope));
        return { scopes, meta };
      });
    },
  };
});

export const tabPanes = (t: TermTab) => panesOf(t.root);

export function tabLabel(t: TermTab, meta: Record<string, PaneMeta>): string {
  const m = meta[t.focus];
  if (!m) return "终端";
  // A run tab keeps its configuration's name; the shell title would just echo the command.
  return m.run ? m.label : m.title || m.label;
}

/** The run pane of a tab (its first pane that runs a command), if any. */
export function tabRun(t: TermTab, meta: Record<string, PaneMeta>): { id: string; meta: PaneMeta } | undefined {
  const id = panesOf(t.root).find((p) => meta[p]?.run);
  return id ? { id, meta: meta[id] } : undefined;
}

/** The pane of a scope whose run configuration `key` is still running (or stopping). */
export function runningPane(meta: Record<string, PaneMeta>, scope: string, key: string): string | undefined {
  return Object.keys(meta).find((id) => {
    const m = meta[id];
    return m.scope === scope && m.runKey === key && m.runState !== "done";
  });
}

/** Whether a pane still has a live process (a running shell or command). */
export function paneLive(m: PaneMeta): boolean {
  return m.run ? m.runState !== "done" : !m.exited;
}

/** Panes of a scope in on-screen order (tabs left to right, splits depth-first). */
export function scopePanes(s: ScopeTerms | undefined): { tab: TermTab; pane: string }[] {
  return s ? s.tabs.flatMap((tab) => panesOf(tab.root).map((pane) => ({ tab, pane }))) : [];
}

export function paneCount(s: ScopeTerms | undefined): number {
  return s ? s.tabs.reduce((n, t) => n + panesOf(t.root).length, 0) : 0;
}

// ---------------------------------------------------------------- shortcuts

/** Shortcut list shown in the UI. */
export const SHORTCUTS: [string, string][] = isMac
  ? [
      ["⌘D / ⌥⇧=", "向右拆分"],
      ["⌘⇧D / ⌥⇧-", "向下拆分"],
      ["⌘⌥ 方向键", "切换到相邻窗格"],
      ["⌥⇧ 方向键", "调整窗格大小"],
      ["⌘⇧↩", "最大化 / 还原当前窗格"],
      ["⌘W", "关闭当前窗格"],
      ["⌘T", "新建终端标签"],
      ["⌃Tab / ⌃⇧Tab", "切换终端标签"],
      ["⌃`", "显示终端 / 返回上一个标签页"],
    ]
  : [
      ["Alt+Shift+= / Ctrl+Shift+D", "向右拆分"],
      ["Alt+Shift+- / Ctrl+Shift+E", "向下拆分"],
      ["Alt+方向键", "切换到相邻窗格"],
      ["Alt+Shift+方向键", "调整窗格大小"],
      ["Ctrl+Shift+Enter", "最大化 / 还原当前窗格"],
      ["Ctrl+Shift+W", "关闭当前窗格"],
      ["Ctrl+Shift+T", "新建终端标签"],
      ["Ctrl+Tab / Ctrl+Shift+Tab", "切换终端标签"],
      ["Ctrl+Shift+C / Ctrl+Shift+V", "复制 / 粘贴（Windows 下有选区时 Ctrl+C 复制，Ctrl+V 粘贴）"],
      ["Ctrl+`", "显示终端 / 返回上一个标签页"],
    ];

const ARROWS: Record<string, Direction> = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" };

type KeyResult = "handled" | "native" | null;

/**
 * Terminal shortcuts. `act` is false for keypress/keyup events, which only need
 * to be kept away from the shell. "native" lets the browser perform the default
 * action (paste), which xterm then picks up.
 */
export function terminalKey(e: KeyboardEvent, scope: string, act = true): KeyResult {
  const st = useTerms.getState();
  const mod = isMac ? e.metaKey : e.ctrlKey;
  const altShift = e.altKey && e.shiftKey && !e.ctrlKey && !e.metaKey;
  const ctrlShift = e.ctrlKey && e.shiftKey && !e.altKey && !e.metaKey;
  const run = (f: () => void): KeyResult => {
    if (act) f();
    return "handled";
  };

  // Splits
  if ((altShift && (e.code === "Equal" || e.code === "NumpadAdd")) || (isMac ? e.metaKey && !e.shiftKey && !e.altKey && e.code === "KeyD" : ctrlShift && e.code === "KeyD"))
    return run(() => st.split(scope, "row"));
  if ((altShift && (e.code === "Minus" || e.code === "NumpadSubtract")) || (isMac ? e.metaKey && e.shiftKey && !e.altKey && e.code === "KeyD" : ctrlShift && e.code === "KeyE"))
    return run(() => st.split(scope, "col"));

  // Focus / resize panes
  const arrow = ARROWS[e.key];
  if (arrow) {
    if (altShift) return run(() => st.resizeFocused(scope, arrow));
    const focusCombo = isMac ? e.metaKey && e.altKey && !e.shiftKey && !e.ctrlKey : e.altKey && !e.shiftKey && !e.ctrlKey && !e.metaKey;
    if (focusCombo) return run(() => st.moveFocus(scope, arrow));
  }

  const tab = st.scopes[scope]?.tabs.find((t) => t.id === st.scopes[scope]?.active);
  if (mod && e.shiftKey && !e.altKey && e.key === "Enter") return run(() => st.toggleZoom(scope));
  if (isMac ? e.metaKey && !e.shiftKey && !e.altKey && e.code === "KeyW" : ctrlShift && e.code === "KeyW")
    return run(() => tab && st.closePane(tab.focus));
  if (isMac ? e.metaKey && !e.shiftKey && !e.altKey && e.code === "KeyT" : ctrlShift && e.code === "KeyT")
    return run(() => {
      const m = tab && st.meta[tab.focus];
      if (m) st.newTab(scope, m.cwd, m.label);
    });

  // Tabs
  if (e.ctrlKey && !e.altKey && !e.metaKey && e.key === "Tab") return run(() => st.cycleTab(scope, e.shiftKey ? -1 : 1));
  if (e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey && (e.key === "PageDown" || e.key === "PageUp"))
    return run(() => st.cycleTab(scope, e.key === "PageDown" ? 1 : -1));

  // Clipboard (macOS uses ⌘C/⌘V natively)
  if (!isMac && tab) {
    const p = rt.get(tab.focus);
    if (ctrlShift && e.code === "KeyC") return run(() => p && copySelection(p.term));
    if (isWindows && e.ctrlKey && !e.shiftKey && !e.altKey && e.code === "KeyC" && p?.term.hasSelection()) return run(() => copySelection(p.term));
    if ((ctrlShift && e.code === "KeyV") || (isWindows && e.ctrlKey && !e.shiftKey && !e.altKey && e.code === "KeyV")) return "native";
  }
  return null;
}

function copySelection(term: Terminal) {
  const text = term.getSelection();
  if (!text) return;
  navigator.clipboard.writeText(text).catch(() => {});
  term.clearSelection();
}

export async function pasteInto(paneId: string) {
  const p = rt.get(paneId);
  if (!p) return;
  try {
    const text = await navigator.clipboard.readText();
    if (text) p.term.paste(text);
  } catch {
    /* clipboard read not permitted: keyboard paste still works */
  }
  p.term.focus();
}

export function copyFrom(paneId: string) {
  const p = rt.get(paneId);
  if (p) copySelection(p.term);
}

export function hasSelection(paneId: string) {
  return !!rt.get(paneId)?.term.hasSelection();
}

export function clearPane(paneId: string) {
  rt.get(paneId)?.term.clear();
}

// ---------------------------------------------------------------- xterm registry

interface PaneRt {
  id: string;
  term: Terminal;
  fit: FitAddon;
  host: HTMLDivElement;
  opened: boolean;
  started: boolean;
  exited: boolean;
  /** The run was stopped by the user (for the exit message). */
  stopped: boolean;
  wantFocus: boolean;
  frame: number;
}

const rt = new Map<string, PaneRt>();

const DARK_ANSI = {
  black: "#1b1f2a", red: "#f07178", green: "#73c991", yellow: "#e5b567", blue: "#7aa2ff", magenta: "#bb9af7", cyan: "#7dcfff", white: "#c0c6d8",
  brightBlack: "#5c6378", brightRed: "#ff8b92", brightGreen: "#9ece6a", brightYellow: "#f0c674", brightBlue: "#9ab8ff", brightMagenta: "#cfb3ff", brightCyan: "#a4e2ff", brightWhite: "#eef1f8",
};
const LIGHT_ANSI = {
  black: "#1f2330", red: "#c4373e", green: "#1f8a4c", yellow: "#9a6a12", blue: "#2f5fd6", magenta: "#7b4cc9", cyan: "#0f7c99", white: "#8a90a2",
  brightBlack: "#5f667a", brightRed: "#d64545", brightGreen: "#1f9d55", brightYellow: "#b7791f", brightBlue: "#3b6cf0", brightMagenta: "#8250df", brightCyan: "#1592b3", brightWhite: "#c4c9d4",
};

const lightQuery = window.matchMedia("(prefers-color-scheme: light)");

function theme(): ITheme {
  const cs = getComputedStyle(document.documentElement);
  const v = (n: string) => cs.getPropertyValue(n).trim();
  const light = lightQuery.matches;
  return {
    background: v("--bg") || (light ? "#ffffff" : "#0f1117"),
    foreground: v("--fg") || (light ? "#1f2330" : "#d8dcea"),
    cursor: v("--accent"),
    cursorAccent: v("--bg"),
    selectionBackground: light ? "rgba(59,108,240,0.25)" : "rgba(122,162,255,0.32)",
    scrollbarSliderBackground: light ? "rgba(0,0,0,0.18)" : "rgba(255,255,255,0.14)",
    scrollbarSliderHoverBackground: light ? "rgba(0,0,0,0.3)" : "rgba(255,255,255,0.24)",
    ...(light ? LIGHT_ANSI : DARK_ANSI),
  };
}

lightQuery.addEventListener("change", () => {
  const t = theme();
  for (const p of rt.values()) p.term.options.theme = t;
});

export const DEFAULT_FONT_SIZE = 13;
const GENERIC_FONTS = new Set(["monospace", "serif", "sans-serif", "system-ui", "ui-monospace", "cursive", "fantasy"]);

function builtinFonts() {
  const mono = getComputedStyle(document.documentElement).getPropertyValue("--mono").trim();
  return isWindows ? `"Cascadia Mono", ${mono || "Consolas, monospace"}` : mono || "Menlo, monospace";
}

/** Split a CSS font-family list into bare family names. */
export function fontNames(list: string): string[] {
  return list
    .split(",")
    .map((f) => f.trim().replace(/^["']|["']$/g, "").trim())
    .filter(Boolean);
}

/** Quote names as needed so a user-typed list ("JetBrainsMono Nerd Font, Consolas") is valid CSS. */
function cssFontList(list: string): string {
  return fontNames(list)
    .map((f) => (GENERIC_FONTS.has(f.toLowerCase()) ? f : `"${f.replace(/"/g, "")}"`))
    .join(", ");
}

/** Font family / size from settings; the user's fonts come first, the built-in stack is the fallback. */
export function terminalFont(): { family: string; size: number } {
  const s = useStore.getState().settings;
  const custom = cssFontList(s?.terminalFontFamily ?? "");
  const size = Math.round(s?.terminalFontSize || DEFAULT_FONT_SIZE);
  return { family: custom ? `${custom}, ${builtinFonts()}` : builtinFonts(), size: Math.min(36, Math.max(8, size)) };
}

/**
 * Whether a font is installed: text drawn with it falls back to a generic
 * family when it is missing, so the width matches that family's.
 */
export function fontInstalled(name: string): boolean {
  const ctx = document.createElement("canvas").getContext("2d");
  if (!ctx || !name.trim()) return false;
  const sample = "mmmmmmmmmmlli10OO@#WwQq\ue0a0\uf07c";
  for (const base of ["monospace", "serif", "sans-serif"]) {
    ctx.font = `48px ${base}`;
    const w0 = ctx.measureText(sample).width;
    ctx.font = `48px "${name.replace(/"/g, "")}", ${base}`;
    if (ctx.measureText(sample).width !== w0) return true;
  }
  return false;
}

/** Re-apply the font settings to every open terminal. */
async function applyFont() {
  const { family, size } = terminalFont();
  try {
    await document.fonts.load(`${size}px ${family}`, "a\ue0a0");
  } catch {
    /* use whatever is available */
  }
  for (const p of rt.values()) {
    if (p.term.options.fontFamily === family && p.term.options.fontSize === size) continue;
    p.term.options.fontFamily = family;
    p.term.options.fontSize = size;
    scheduleFit(p);
  }
}

useStore.subscribe((st, prev) => {
  const a = st.settings, b = prev.settings;
  if (a?.terminalFontFamily !== b?.terminalFontFamily || a?.terminalFontSize !== b?.terminalFontSize) applyFont();
});

function ensurePane(id: string): PaneRt {
  let p = rt.get(id);
  if (p) return p;
  const font = terminalFont();
  const term = new Terminal({
    fontFamily: font.family,
    fontSize: font.size,
    lineHeight: 1.15,
    cursorBlink: true,
    scrollback: 10000,
    allowProposedApi: true,
    macOptionIsMeta: false,
    theme: theme(),
    ...(isWindows ? { windowsPty: { backend: "conpty" as const } } : {}),
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  const host = document.createElement("div");
  host.className = "term-host";
  p = { id, term, fit, host, opened: false, started: false, exited: false, stopped: false, wantFocus: false, frame: 0 };
  const self = p;
  term.attachCustomKeyEventHandler((e) => {
    const scope = useTerms.getState().meta[id]?.scope;
    if (!scope) return true;
    const r = terminalKey(e, scope, e.type === "keydown");
    if (r === "handled") {
      e.preventDefault();
      e.stopPropagation();
      return false;
    }
    return r !== "native";
  });
  term.onData((d) => {
    if (self.exited) {
      // A finished run restarts on Enter; any other key closes it.
      const st = useTerms.getState();
      if (d === "\r" && st.meta[id]?.run) st.rerun(id);
      else st.closePane(id);
    }
    else if (self.started) api.termWrite(id, d).catch(() => {});
  });
  term.onResize(({ cols, rows }) => {
    if (self.started && !self.exited) api.termResize(id, cols, rows).catch(() => {});
  });
  term.onTitleChange((t) => useTerms.getState().setTitle(id, t));
  rt.set(id, p);
  return p;
}

function start(p: PaneRt) {
  const meta = useTerms.getState().meta[p.id];
  if (!meta) return;
  p.started = true;
  const ch = new Channel<TermEvent>();
  ch.onmessage = (ev) => {
    if (ev.type === "data") p.term.write(ev.data);
    else onExit(p, ev.code);
  };
  if (meta.run) p.term.write(`\x1b[2m${meta.cwd}\x1b[0m\r\n\x1b[32m▶\x1b[0m ${meta.run.trim().replace(/\r?\n/g, "\r\n  ")}\r\n\r\n`);
  api.termOpen(p.id, meta.cwd, meta.run ?? null, p.term.cols, p.term.rows, ch).catch((e) => {
    if (meta.run) useTerms.getState().setRunState(p.id, "done");
    else useTerms.getState().setExited(p.id);
    p.exited = true;
    p.term.write(`\x1b[31m${errMsg(e)}\x1b[0m\r\n\x1b[2m按任意键关闭此窗格\x1b[0m`);
  });
}

function onExit(p: PaneRt, code: number | null) {
  if (p.exited || !rt.has(p.id)) return;
  p.exited = true;
  const meta = useTerms.getState().meta[p.id];
  if (meta?.run) {
    // A run's output stays readable after it ends.
    useTerms.getState().setRunState(p.id, "done");
    const what = p.stopped ? "已停止" : `运行结束${code == null ? "" : `，代码 ${code}`}`;
    p.term.write(`\r\n\x1b[2m[${what}] 按 Enter 重新运行，按其他键关闭\x1b[0m`);
    return;
  }
  if (code === 0) {
    useTerms.getState().closePane(p.id);
    return;
  }
  useTerms.getState().setExited(p.id);
  p.term.write(`\r\n\x1b[2m[进程已退出${code == null ? "" : `，代码 ${code}`}] 按任意键关闭此窗格\x1b[0m`);
}

function fitNow(p: PaneRt) {
  p.frame = 0;
  if (!p.host.isConnected || !p.opened) return;
  const d = p.fit.proposeDimensions();
  if (!d || !Number.isFinite(d.cols) || !Number.isFinite(d.rows) || d.cols < 2 || d.rows < 1) return;
  if (d.cols !== p.term.cols || d.rows !== p.term.rows) p.fit.fit();
  if (!p.started) start(p);
}

function scheduleFit(p: PaneRt) {
  if (!p.frame) p.frame = requestAnimationFrame(() => fitNow(p));
}

/** Mount a pane's terminal into `el`; returns the detach function. */
export function attachPane(id: string, el: HTMLElement): () => void {
  const p = ensurePane(id);
  el.appendChild(p.host);
  if (!p.opened) {
    p.term.open(p.host);
    p.opened = true;
    p.term.textarea?.addEventListener("focus", () => useTerms.getState().setFocus(id));
  }
  const ro = new ResizeObserver(() => scheduleFit(p));
  ro.observe(el);
  requestAnimationFrame(() => {
    fitNow(p);
    p.term.refresh(0, p.term.rows - 1);
    if (p.wantFocus) {
      p.wantFocus = false;
      p.term.focus();
    }
  });
  return () => {
    ro.disconnect();
    if (p.host.parentElement === el) el.removeChild(p.host);
  };
}

/** Focus a pane once it is (or becomes) visible. */
export function focusSoon(id: string) {
  const p = ensurePane(id);
  p.wantFocus = true;
  requestAnimationFrame(() => {
    if (p.host.isConnected && p.opened) {
      p.wantFocus = false;
      p.term.focus();
    }
  });
}

function disposePane(id: string) {
  const p = rt.get(id);
  if (!p) return;
  rt.delete(id);
  if (p.frame) cancelAnimationFrame(p.frame);
  if (p.started && !p.exited) api.termClose(id).catch(() => {});
  p.exited = true;
  p.term.dispose();
  p.host.remove();
}
