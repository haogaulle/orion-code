/** Animations for the AI session view: live status line, Orion constellation, turn finale. */
import { useEffect, useRef, useState } from "react";
import { useStore } from "../lib/store";
import type { ChatItem, MotionSettings } from "../lib/types";
import { baseName } from "../lib/util";

const OFF: MotionSettings = { enabled: false, shimmer: false, orion: false, finale: false };

/** Effective per-effect flags: the master switch gates the rest. */
export function useMotion(): MotionSettings {
  const m = useStore((s) => s.settings?.motion);
  if (!m || !m.enabled) return OFF;
  return m;
}

export function prefersReducedMotion() {
  try {
    return matchMedia("(prefers-reduced-motion: reduce)").matches;
  } catch {
    return false;
  }
}

/* ---------- status line ---------- */

/** What the agent is doing right now, from the latest item of the running turn. */
export function liveStatus(items: ChatItem[]): string {
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if (it.kind === "user" || it.kind === "turn") break;
    if (it.kind === "tool" && it.tool) {
      const t = it.tool;
      if (t.status !== "running") return "正在思考";
      const file = t.files?.[0] ? baseName(t.files[0]) : t.title ? baseName(t.title) : "";
      switch (t.name) {
        case "Read":
          return file ? `正在阅读 ${file}` : "正在阅读文件";
        case "Edit":
        case "MultiEdit":
        case "Write":
        case "NotebookEdit":
          return file ? `正在修改 ${file}` : "正在修改文件";
        case "Grep":
        case "Glob":
        case "WebSearch":
          return "正在搜索";
        case "WebFetch":
          return "正在读取网页";
        case "Bash":
        case "Shell":
          return "正在运行命令";
        case "TodoWrite":
          return "正在整理待办";
        case "Task":
        case "Agent":
          return "子任务进行中";
        default:
          return `正在调用 ${t.name}`;
      }
    }
    if (it.kind === "assistant") return "正在撰写回复";
    if (it.kind === "reasoning") return "正在思考";
  }
  return "正在工作";
}

/** Start time of the current turn: the last user message. */
export function turnStart(items: ChatItem[]): number | null {
  for (let i = items.length - 1; i >= 0; i--) if (items[i].kind === "user") return items[i].ts;
  return null;
}

export function Elapsed({ since }: { since: number }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 100);
    return () => clearInterval(id);
  }, []);
  return <span className="elapsed">{(Math.max(0, now - since) / 1000).toFixed(1)}s</span>;
}

/* ---------- Orion constellation ---------- */

type Star = [key: string, x: number, y: number, r: number, color: string];
/** Orion's eight brightest stars, in lighting order, with their real tints. */
const STARS: Star[] = [
  ["betelgeuse", 22, 28, 3.0, "var(--st-red)"],
  ["bellatrix", 76, 32, 2.3, "var(--st-blue)"],
  ["alnitak", 40, 63, 2.1, "var(--st-blue)"],
  ["alnilam", 50, 59, 2.2, "var(--st-blue)"],
  ["mintaka", 60, 55, 2.0, "var(--st-blue)"],
  ["saiph", 30, 108, 2.1, "var(--st-blue)"],
  ["rigel", 80, 102, 3.0, "var(--st-blue)"],
  ["meissa", 50, 8, 1.8, "var(--st-white)"],
];
const LINES: [string, string][] = [
  ["meissa", "betelgeuse"], ["meissa", "bellatrix"], ["betelgeuse", "alnitak"], ["bellatrix", "mintaka"],
  ["alnitak", "alnilam"], ["alnilam", "mintaka"], ["alnitak", "saiph"], ["mintaka", "rigel"],
];
const POS = Object.fromEntries(STARS.map(([k, x, y]) => [k, [x, y] as const]));
const ORDER = Object.fromEntries(STARS.map(([k], i) => [k, i]));

/** Steps of the current turn: finished tools, plus one once the reply starts. */
export function turnSteps(items: ChatItem[]): { steps: number; finished: "ok" | "failed" | null } {
  let steps = 0;
  let replied = false;
  let finished: "ok" | "failed" | null = null;
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if (it.kind === "user") break;
    if (it.kind === "turn" && finished === null && steps === 0 && !replied) finished = it.stats?.ok === false ? "failed" : "ok";
    if (it.kind === "tool" && it.tool && it.tool.status !== "running") steps++;
    if (it.kind === "assistant" && it.text) replied = true;
  }
  return { steps: steps + (replied ? 1 : 0), finished };
}

export function OrionStars({ steps, complete, celebrate }: { steps: number; complete: boolean; celebrate: boolean }) {
  const n = STARS.length;
  const round = steps > 0 ? Math.ceil(steps / n) : 1;
  const target = complete ? n : steps === 0 ? 0 : steps - (round - 1) * n;
  // Stars light one at a time, so a burst of steps (or the end of a turn) still reads as a sequence.
  const [shown, setShown] = useState(target);
  useEffect(() => {
    if (shown > target) {
      setShown(target);
      return;
    }
    if (shown === target) return;
    const id = setTimeout(() => setShown((s) => s + 1), prefersReducedMotion() ? 0 : 150);
    return () => clearTimeout(id);
  }, [shown, target]);
  const lit = (k: string) => ORDER[k] < shown;
  const twinkle = complete && shown === n;

  return (
    <div className={`orion ${twinkle ? "complete" : ""} ${twinkle && celebrate ? "celebrate" : ""}`} title="本轮每完成一步点亮一颗星">
      <div className="orion-count">
        {round > 1 && <span className="orion-round">第 {round} 轮 · </span>}
        <b>{shown}</b> / {n}
      </div>
      <svg viewBox="0 0 100 120" aria-hidden>
        {LINES.map(([a, b]) => (
          <line key={`g${a}${b}`} className="ghost" x1={POS[a][0]} y1={POS[a][1]} x2={POS[b][0]} y2={POS[b][1]} />
        ))}
        {LINES.map(([a, b]) => (
          <line key={`l${a}${b}`} className={`ln ${lit(a) && lit(b) ? "drawn" : ""}`} pathLength={1} x1={POS[a][0]} y1={POS[a][1]} x2={POS[b][0]} y2={POS[b][1]} />
        ))}
        {STARS.map(([k, x, y, r, c], i) => (
          <g key={k} className={`st ${lit(k) ? "lit" : ""}`} style={{ "--c": c, "--d": `${(i * 0.23).toFixed(2)}s` } as React.CSSProperties}>
            <circle className="halo" cx={x} cy={y} r={r * 3.2} />
            <circle className="core" cx={x} cy={y} r={r} />
          </g>
        ))}
        <line className="shoot" x1={98} y1={-6} x2={112} y2={-16} />
      </svg>
    </div>
  );
}

/* ---------- finale ---------- */

/** A number whose digits roll like an odometer when it changes. */
export function Odometer({ value, animate }: { value: number; animate: boolean }) {
  const s = value.toLocaleString("en-US");
  if (!animate) return <>{s}</>;
  return (
    <span className="odo">
      {[...s].map((ch, i) =>
        /\d/.test(ch) ? (
          <span className="odo-d" key={s.length - i}>
            <span className="odo-strip" style={{ transform: `translateY(${-Number(ch) * 10}%)` }}>
              {"0123456789".split("").map((d) => <span key={d}>{d}</span>)}
            </span>
          </span>
        ) : (
          <span key={`c${s.length - i}`}>{ch}</span>
        ),
      )}
    </span>
  );
}

export interface TurnSummary {
  tools: number;
  files: number;
}

/** Tool and changed-file counts per turn item, from the items between it and the previous user message. */
export function turnSummaries(items: ChatItem[]): Record<string, TurnSummary> {
  const out: Record<string, TurnSummary> = {};
  let tools = 0;
  let files = new Set<string>();
  for (const it of items) {
    if (it.kind === "user") {
      tools = 0;
      files = new Set();
    } else if (it.kind === "tool" && it.tool) {
      tools++;
      for (const f of it.tool.files ?? []) files.add(f);
    } else if (it.kind === "turn") {
      out[it.id] = { tools, files: files.size };
      tools = 0;
      files = new Set();
    }
  }
  return out;
}

/** A short burst of confetti from a point on screen, on a canvas that removes itself. */
export function confetti(x: number, y: number) {
  if (prefersReducedMotion()) return;
  const c = document.createElement("canvas");
  c.className = "confetti";
  document.body.append(c);
  const w = window.innerWidth;
  const h = window.innerHeight;
  const dpr = window.devicePixelRatio || 1;
  c.width = w * dpr;
  c.height = h * dpr;
  const g = c.getContext("2d");
  if (!g) return c.remove();
  g.scale(dpr, dpr);
  const cs = getComputedStyle(document.documentElement);
  const cols = ["--accent", "--green", "--yellow", "--purple", "--st-red"].map((v) => cs.getPropertyValue(v).trim() || "#7aa2ff");
  const parts = Array.from({ length: 56 }, () => {
    const a = -Math.PI / 2 + (Math.random() - 0.5) * Math.PI * 1.2;
    const s = 2.4 + Math.random() * 4.6;
    return {
      x, y, vx: Math.cos(a) * s * 1.2, vy: Math.sin(a) * s, r: Math.random() * 6, vr: (Math.random() - 0.5) * 0.45,
      w: 3 + Math.random() * 4, h: 2 + Math.random() * 2.5, c: cols[(Math.random() * cols.length) | 0],
    };
  });
  const t0 = performance.now();
  const frame = (now: number) => {
    const t = now - t0;
    g.clearRect(0, 0, w, h);
    g.globalAlpha = Math.max(0, 1 - t / 1600);
    for (const p of parts) {
      p.vy += 0.15;
      p.vx *= 0.985;
      p.x += p.vx;
      p.y += p.vy;
      p.r += p.vr;
      g.save();
      g.translate(p.x, p.y);
      g.rotate(p.r);
      g.fillStyle = p.c;
      g.fillRect(-p.w / 2, -p.h / 2, p.w, p.h);
      g.restore();
    }
    if (t < 1600) requestAnimationFrame(frame);
    else c.remove();
  };
  requestAnimationFrame(frame);
}

/** True for a few seconds after `running` goes from true to false while mounted. */
export function useJustFinished(running: boolean, key: string) {
  const prev = useRef({ running, key });
  const [on, setOn] = useState(false);
  useEffect(() => {
    const p = prev.current;
    prev.current = { running, key };
    if (p.key !== key || running) setOn(false);
    else if (p.running) setOn(true);
  }, [running, key]);
  useEffect(() => {
    if (!on) return;
    const id = setTimeout(() => setOn(false), 4000);
    return () => clearTimeout(id);
  }, [on]);
  return on;
}
