import { memo, useEffect, useImperativeHandle, useRef, useState, forwardRef, type ReactNode } from "react";
import type { Commit } from "../lib/types";
import { fmtDate, graphColor } from "../lib/util";

export const ROW = 28;
const LANE = 14;
const MAX_LANES = 28;

const GraphCell = memo(function GraphCell({ c, width, isHead }: { c: Commit; width: number; isHead: boolean }) {
  const x = (lane: number) => Math.min(lane, MAX_LANES - 1) * LANE + LANE / 2 + 4;
  const ys = [0, ROW / 2, ROW];
  const cx = x(c.graph.col);
  const merge = c.parents.length > 1;
  const color = graphColor(c.graph.color);
  return (
    <svg width={width} height={ROW} className="graph-svg">
      {c.graph.segs.map((s, i) => {
        const x1 = x(s.x1), x2 = x(s.x2), y1 = ys[s.y1], y2 = ys[s.y2];
        const d = x1 === x2 ? `M${x1} ${y1}L${x2} ${y2}` : `M${x1} ${y1}C${x1} ${(y1 + y2) / 2} ${x2} ${(y1 + y2) / 2} ${x2} ${y2}`;
        return <path key={i} d={d} stroke={graphColor(s.c)} strokeWidth={2} fill="none" />;
      })}
      {isHead && <circle cx={cx} cy={ROW / 2} r={7} fill="none" stroke={color} strokeWidth={1.5} />}
      <circle cx={cx} cy={ROW / 2} r={merge ? 3.5 : 4.5} fill={merge ? "var(--bg)" : color} stroke={color} strokeWidth={2} />
    </svg>
  );
});

export interface CommitGraphHandle {
  scrollToHash: (hashPrefix: string) => boolean;
}

export const CommitGraph = forwardRef<CommitGraphHandle, {
  commits: Commit[];
  lanes: number;
  head?: string | null;
  selected?: string | null;
  onSelect: (c: Commit) => void;
  onMenu: (e: React.MouseEvent, c: Commit) => void;
  onNearEnd?: () => void;
  footer?: ReactNode;
}>(function CommitGraph({ commits, lanes, head, selected, onSelect, onMenu, onNearEnd, footer }, ref) {
  const box = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [height, setHeight] = useState(600);
  const width = Math.min(Math.max(lanes, 1), MAX_LANES) * LANE + 10;

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setHeight(el.clientHeight));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useImperativeHandle(ref, () => ({
    scrollToHash: (prefix) => {
      const i = commits.findIndex((c) => c.hash.startsWith(prefix));
      if (i < 0 || !box.current) return false;
      const el = box.current;
      const top = i * ROW;
      if (top < el.scrollTop || top > el.scrollTop + el.clientHeight - ROW * 2) el.scrollTop = Math.max(0, top - el.clientHeight / 3);
      onSelect(commits[i]);
      return true;
    },
  }), [commits, onSelect]);

  const start = Math.max(0, Math.floor(scrollTop / ROW) - 10);
  const end = Math.min(commits.length, Math.ceil((scrollTop + height) / ROW) + 10);

  useEffect(() => {
    if (end >= commits.length - 50) onNearEnd?.();
  }, [end, commits.length, onNearEnd]);

  const rows = [];
  for (let i = start; i < end; i++) {
    const c = commits[i];
    rows.push(
      <div
        key={c.hash}
        className={`commit-row ${selected === c.hash ? "sel" : ""}`}
        style={{ top: i * ROW }}
        onClick={() => onSelect(c)}
        onContextMenu={(e) => onMenu(e, c)}
      >
        <GraphCell c={c} width={width} isHead={c.hash === head} />
        <div className="commit-msg">
          {c.refs.map((r) => (
            <span key={r.kind + r.name} title={r.name} className={`ref ref-${r.kind}`} style={r.kind === "local" || r.kind === "head" ? { borderColor: graphColor(c.graph.color) } : undefined}>
              {r.name}
            </span>
          ))}
          <span className="subj" title={c.subject}>{c.subject}</span>
        </div>
        <div className="commit-author ellipsis" title={c.email}>{c.author}</div>
        <div className="commit-date">{fmtDate(c.time)}</div>
        <div className="commit-hash mono">{c.short}</div>
      </div>,
    );
  }

  return (
    <div className="graph-scroll" ref={box} onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}>
      <div style={{ height: commits.length * ROW, position: "relative" }}>{rows}</div>
      {footer}
    </div>
  );
});
