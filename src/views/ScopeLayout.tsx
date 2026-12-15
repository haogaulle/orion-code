import { useEffect, useRef, useState, type ReactNode } from "react";
import { useStore } from "../lib/store";
import { useFiles } from "../lib/files";
import { useTerms } from "../lib/terminal";
import { isMac, isSideToggleKey, SIDE_TOGGLE_HINT } from "../lib/keys";
import { Icon } from "../components/Icon";
import { TabBar, useFilesShow, useTerminalToggle } from "./RepoView";

export type Tab = "sessions" | "files" | "history" | "changes" | "terminal";
export type Pane = Exclude<Tab, "sessions">;
const TABS: Tab[] = ["sessions", "files", "history", "changes", "terminal"];
const PANES: Pane[] = ["files", "history", "changes", "terminal"];

export type Counts = Partial<Record<Tab, number | undefined>>;

/** Labels and icons per tab; the side panel calls the history tab just "分支". */
const META: Record<Tab, { tab: string; side: string; icon: string }> = {
  sessions: { tab: "AI 会话", side: "AI 会话", icon: "chat" },
  files: { tab: "文件", side: "文件", icon: "folder" },
  history: { tab: "分支与历史", side: "分支", icon: "history" },
  changes: { tab: "改动", side: "改动", icon: "file" },
  terminal: { tab: "终端", side: "终端", icon: "terminal" },
};

const SIDE_MIN = 300;
const SIDE_DEFAULT = 520;
/** Room the chat area keeps when the side panel is dragged wide. */
const MAIN_MIN = 520;
/** Width of the icon rail at the right edge (matches .side-rail). */
const RAIL_W = 52;
/** Maximizes / restores the side panel (⌘⇧M on macOS). */
const MAX_HINT = isMac ? "⌘⇧M" : "Ctrl+Shift+M";

function load<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v === null ? fallback : (JSON.parse(v) as T);
  } catch {
    return fallback;
  }
}
function save(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    /* ignore */
  }
}

/**
 * The body of a repo / worktree / workspace view, in the layout chosen in settings:
 * - "chat" (default): AI sessions fill the view, the other four live in a collapsible right side panel;
 * - "tabs": AI sessions, files, branches, changes and terminal as top tabs.
 * `render` draws one tab; `show` switches to a tab (or opens it in the side panel).
 */
export function ScopeLayout({
  id,
  termKey,
  counts,
  render,
}: {
  /** Key for remembering the open tab, e.g. "repo.<id>". */
  id: string;
  termKey: string;
  counts: Counts;
  render: (tab: Tab, show: (t: Tab) => void) => ReactNode;
}) {
  const layout = useStore((s) => s.settings?.layout) === "tabs" ? "tabs" : "chat";
  return layout === "chat" ? (
    <ChatLayout key={id} id={id} termKey={termKey} counts={counts} render={render} />
  ) : (
    <TabsLayout key={id} id={id} termKey={termKey} counts={counts} render={render} />
  );
}

type Props = Parameters<typeof ScopeLayout>[0];

/**
 * Show-terminal requests already handled, per scope. Kept outside the view so a
 * request made just before the view mounts (e.g. from the global terminal list,
 * which selects the scope and then asks for its terminal) is still honoured.
 */
const shownReq: Record<string, number> = {};

/** Call `show` when something (e.g. a run configuration) asks this scope to show its terminal. */
function useTerminalShow(termKey: string, show: () => void) {
  const req = useTerms((s) => s.showReq[termKey] ?? 0);
  useEffect(() => {
    if (req !== (shownReq[termKey] ?? 0)) {
      shownReq[termKey] = req;
      show();
    }
  }, [req, termKey]); // eslint-disable-line react-hooks/exhaustive-deps
}

function TabsLayout({ id, termKey, counts, render }: Props) {
  const [tab, setTab] = useState<Tab>(() => {
    let saved: string | null = null;
    try {
      saved = localStorage.getItem(`tab.${id}`);
    } catch {
      /* ignore */
    }
    return TABS.includes(saved as Tab) ? (saved as Tab) : "sessions";
  });
  useEffect(() => {
    const open = () => setTab("sessions");
    window.addEventListener("oc-show-session", open);
    return () => window.removeEventListener("oc-show-session", open);
  }, []);
  useTerminalToggle(tab, setTab);
  useFilesShow(termKey, setTab);
  useTerminalShow(termKey, () => setTab("terminal"));
  useEffect(() => {
    try {
      localStorage.setItem(`tab.${id}`, tab);
    } catch {
      /* ignore */
    }
  }, [tab, id]);
  return (
    <>
      <TabBar tab={tab} setTab={setTab} tabs={TABS.map((t) => [t, META[t].tab, META[t].icon, counts[t]])} />
      <div className="view-body">{render(tab, setTab)}</div>
    </>
  );
}

interface Side {
  pane: Pane;
  open: boolean;
  /** The panel fills the whole view, hiding the chat (which stays mounted). */
  max?: boolean;
}

function ChatLayout({ id, termKey, counts, render }: Props) {
  const [side, setSide] = useState<Side>(() => {
    const s = load<Partial<Side>>(`side.${id}`, {});
    return { pane: PANES.includes(s.pane as Pane) ? (s.pane as Pane) : "files", open: s.open ?? true, max: !!s.max };
  });
  const [width, setWidth] = useState(() => load<number>("side.width", SIDE_DEFAULT));
  /** Where Ctrl+` returns to after showing the terminal. */
  const before = useRef<Side | null>(null);

  useEffect(() => {
    const open = () => setSide((s) => ({ ...s, max: false }));
    window.addEventListener("oc-show-session", open);
    return () => window.removeEventListener("oc-show-session", open);
  }, []);
  useEffect(() => save(`side.${id}`, side), [side, id]);
  useEffect(() => save("side.width", width), [width]);

  const show = (t: Tab) => {
    if (t === "sessions") return;
    setSide((s) => ({ ...s, pane: t, open: true }));
  };

  // Ctrl+` opens the terminal in the side panel, and pressing it again puts the panel back as it was.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey && e.code === "Backquote") {
        e.preventDefault();
        setSide((s) => {
          if (s.open && s.pane === "terminal") {
            const b = before.current;
            before.current = null;
            return b && !(b.open && b.pane === "terminal") ? b : { ...s, open: false };
          }
          before.current = s;
          return { ...s, pane: "terminal", open: true };
        });
      } else if (
        (isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) &&
        e.shiftKey &&
        !e.altKey &&
        e.code === "KeyM" &&
        !e.repeat
      ) {
        // Ctrl+Shift+M maximizes the side panel (opening it if needed), and restores it when pressed again.
        e.preventDefault();
        e.stopPropagation();
        setSide((s) => (s.open && s.max ? { ...s, max: false } : { ...s, open: true, max: true }));
      } else if (isSideToggleKey(e)) {
        // Ctrl+Alt+B shows / hides the side panel; capture phase, so the editor and the terminal do not get it first.
        e.preventDefault();
        e.stopPropagation();
        setSide((s) => (s.open ? { ...s, open: false, max: false } : { ...s, open: true }));
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  useTerminalShow(termKey, () => setSide((s) => ({ ...s, pane: "terminal", open: true })));

  // Opening a file elsewhere (e.g. from the changes list) shows the Files pane.
  const req = useFiles((s) => s.scopes[termKey]?.showReq ?? 0);
  const seen = useRef(req);
  useEffect(() => {
    if (req !== seen.current) {
      seen.current = req;
      setSide((s) => ({ ...s, pane: "files", open: true }));
    }
  }, [req]);

  // The panel's maximum width follows the space this layout really has (window minus the app sidebar).
  const box = useRef<HTMLDivElement>(null);
  const [boxW, setBoxW] = useState(() => window.innerWidth);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setBoxW(el.clientWidth));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const clampW = (w: number) => Math.round(Math.max(SIDE_MIN, Math.min(w, boxW - RAIL_W - MAIN_MIN)));
  const drag = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const x0 = e.clientX;
    const w0 = width;
    const move = (ev: PointerEvent) => setWidth(clampW(w0 - (ev.clientX - x0)));
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      document.body.classList.remove("resizing-row");
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    document.body.classList.add("resizing-row");
  };

  /** Closing the panel also leaves the maximized state, so reopening it never hides the chat by surprise. */
  const close = (s: Side): Side => ({ ...s, open: false, max: false });
  const pick = (p: Pane) => setSide((s) => (s.open && s.pane === p ? close(s) : { ...s, pane: p, open: true }));
  const toggleMax = () => setSide((s) => ({ ...s, open: true, max: !(s.open && s.max) }));
  const max = side.open && !!side.max;

  return (
    <div className={`view-body chat-layout${max ? " side-max" : ""}`} ref={box}>
      {/* Hidden rather than unmounted while the panel is maximized, so the chat keeps its state and scroll. */}
      <div className="chat-layout-main" hidden={max}>{render("sessions", show)}</div>
      {side.open && (
        <>
          {!max && <div className="side-divider" onPointerDown={drag} onDoubleClick={() => setWidth(clampW(SIDE_DEFAULT))} />}
          <aside className="work-side" style={max ? undefined : { width: clampW(width) }}>
            <div className="work-side-head" onDoubleClick={(e) => e.target === e.currentTarget && toggleMax()}>
              <Icon name={META[side.pane].icon} size={14} />
              <span className="grow">{META[side.pane].side}</span>
              <button className="icon-btn" title={max ? `还原侧边栏 (${MAX_HINT})` : `最大化侧边栏 (${MAX_HINT})`} onClick={toggleMax}>
                <Icon name={max ? "restore" : "maximize"} size={14} />
              </button>
              <button className="icon-btn" title={`收起侧边栏 (${SIDE_TOGGLE_HINT})`} onClick={() => setSide(close)}>
                <Icon name="x" size={14} />
              </button>
            </div>
            <div className="work-side-body">{render(side.pane, show)}</div>
          </aside>
        </>
      )}
      <nav className="side-rail">
        {PANES.map((p) => (
          <button
            key={p}
            className={side.open && side.pane === p ? "on" : ""}
            title={side.open && side.pane === p ? `收起${META[p].side}` : META[p].side}
            onClick={() => pick(p)}
          >
            <Icon name={META[p].icon} size={17} />
            <span className="rail-label">{META[p].side}</span>
            {!!counts[p] && <span className="rail-count">{counts[p]! > 99 ? "99+" : counts[p]}</span>}
          </button>
        ))}
        <span className="grow" />
        <button title={`${side.open ? "收起侧边栏" : "展开侧边栏"} (${SIDE_TOGGLE_HINT})`} onClick={() => setSide((s) => (s.open ? close(s) : { ...s, open: true }))}>
          <Icon name="splitRight" size={16} />
        </button>
      </nav>
    </div>
  );
}
