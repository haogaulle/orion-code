import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Icon } from "./Icon";
import type { BranchInfo } from "../lib/types";

/** A branch dropdown: local branches first, then remote branches grouped by remote, each remote group collapsible. */
export function BranchSelect({ locals, localLabel, remotes, value, placeholder, onChange, grow }: {
  locals: BranchInfo[];
  localLabel: string;
  remotes: BranchInfo[];
  value: string;
  placeholder?: string;
  onChange: (name: string) => void;
  grow?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [pos, setPos] = useState<{ left: number; top: number; width: number; maxHeight: number; up: boolean } | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const btn = useRef<HTMLButtonElement>(null);

  const byRemote = new Map<string, BranchInfo[]>();
  for (const b of remotes) {
    const r = b.remote ?? "remote";
    byRemote.set(r, [...(byRemote.get(r) ?? []), b]);
  }
  const q = query.trim().toLowerCase();
  const match = (b: BranchInfo) => !q || b.name.toLowerCase().includes(q);
  const shownLocals = locals.filter(match);
  const groups = [...byRemote.entries()].map(([r, list]) => [r, list.filter(match)] as const).filter(([, l]) => !q || l.length > 0);
  const selectedRemote = remotes.find((b) => b.name === value)?.remote ?? null;

  // Opening: expand the remote group holding the current value, keep the others collapsed.
  useEffect(() => {
    if (open) setExpanded(new Set(selectedRemote ? [selectedRemote] : []));
    else setQuery("");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  useLayoutEffect(() => {
    if (!open || !btn.current) return;
    const place = () => {
      const r = btn.current!.getBoundingClientRect();
      const below = window.innerHeight - r.bottom - 12;
      const above = r.top - 12;
      const up = below < 220 && above > below;
      setPos({ left: r.left, top: up ? r.top - 4 : r.bottom + 4, width: Math.max(r.width, 240), maxHeight: Math.min(380, up ? above : below), up });
    };
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const down = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && setOpen(false);
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        setOpen(false);
      }
    };
    window.addEventListener("mousedown", down);
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("mousedown", down);
      window.removeEventListener("keydown", key, true);
    };
  }, [open]);

  const pick = (name: string) => {
    setOpen(false);
    if (name !== value) onChange(name);
  };
  const toggle = (r: string) => {
    const next = new Set(expanded);
    if (next.has(r)) next.delete(r);
    else next.add(r);
    setExpanded(next);
  };
  const item = (b: BranchInfo, label: string) => (
    <button key={b.fullRef} type="button" role="option" aria-selected={b.name === value} className="picker-item" onClick={() => pick(b.name)}>
      <span className="check">{b.name === value && <Icon name="check" size={13} />}</span>
      <span className="picker-text"><span className="ellipsis">{label}</span></span>
    </button>
  );
  const firstMatch = shownLocals[0] ?? groups.find(([, l]) => l.length > 0)?.[1][0];

  return (
    <div className={`branch-select ${grow ? "grow" : ""}`} ref={ref}>
      <button ref={btn} type="button" className={`input sm branch-select-btn ${open ? "open" : ""}`} onClick={() => setOpen((o) => !o)}>
        <span className={`ellipsis ${value ? "" : "muted"}`}>{value || placeholder || "选择分支"}</span>
        <Icon name="chevron" size={11} className="caret" />
      </button>
      {open && pos && (
        <div
          className="picker-menu branch-select-menu"
          role="listbox"
          style={{ left: pos.left, width: pos.width, ...(pos.up ? { bottom: window.innerHeight - pos.top } : { top: pos.top }), maxHeight: pos.maxHeight }}
        >
          {locals.length + remotes.length > 8 && (
            <input
              className="input sm picker-search"
              autoFocus
              placeholder="搜索分支…"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && firstMatch && pick(firstMatch.name)}
            />
          )}
          <div className="picker-list">
            {shownLocals.length > 0 && <div className="picker-head">{localLabel}</div>}
            {shownLocals.map((b) => item(b, b.name))}
            {groups.map(([r, list]) => {
              const isOpen = !!q || expanded.has(r);
              return (
                <div key={r}>
                  <button type="button" className="branch-select-group" onClick={() => toggle(r)} disabled={!!q}>
                    <Icon name="chevron" size={11} className={`caret ${isOpen ? "open" : ""}`} />
                    <Icon name="cloud" size={12} />
                    <span className="ellipsis grow">远程 · {r}</span>
                    <span className="muted">{list.length}</span>
                  </button>
                  {isOpen && list.map((b) => item(b, b.name.slice(r.length + 1)))}
                </div>
              );
            })}
            {shownLocals.length === 0 && groups.length === 0 && <div className="picker-note">{q ? "没有匹配的分支" : "没有可选的分支"}</div>}
          </div>
        </div>
      )}
    </div>
  );
}
