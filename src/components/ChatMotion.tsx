/** Animations for the AI session view: live status line, turn finale. */
import { useEffect, useRef, useState } from "react";
import { useStore } from "../lib/store";
import type { ChatItem, MotionSettings } from "../lib/types";
import { baseName } from "../lib/util";

const OFF: MotionSettings = { enabled: false, shimmer: false, finale: false };

/** Effective per-effect flags: the master switch gates the rest. */
export function useMotion(): MotionSettings {
  const m = useStore((s) => s.settings?.motion);
  if (!m || !m.enabled) return OFF;
  return m;
}

/* ---------- status line ---------- */

/** What the agent is doing right now, from the latest item of the running turn. */
export function liveStatus(items: ChatItem[]): string {
  for (let i = items.length - 1; i >= 0; i--) {
    const it = items[i];
    if (it.kind === "user" || it.kind === "turn") break;
    if (it.kind === "question" && it.question?.status === "pending" && !it.question.async) return "等待你的回答";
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

/* ---------- finale ---------- */

/**
 * A number whose digits roll like an odometer when it changes. Digits that appear after the
 * first render (the number grew longer) roll up from 0 instead of popping in.
 * Plays even when the OS asks for reduced motion: the "完成仪式" setting is the user's choice.
 */
export function Odometer({ value, animate }: { value: number; animate: boolean }) {
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
  }, []);
  const s = value.toLocaleString("en-US");
  if (!animate) return <>{s}</>;
  return (
    <span className="odo">
      {[...s].map((ch, i) =>
        /\d/.test(ch) ? (
          <OdoDigit key={s.length - i} d={Number(ch)} fromZero={mounted.current} />
        ) : (
          <span key={`c${s.length - i}`}>{ch}</span>
        ),
      )}
    </span>
  );
}

function OdoDigit({ d, fromZero }: { d: number; fromZero: boolean }) {
  const [at, setAt] = useState(fromZero ? 0 : d);
  useEffect(() => {
    if (at === d) return;
    // Two frames, so a freshly mounted strip is painted at its start position before it moves.
    let id = requestAnimationFrame(() => {
      id = requestAnimationFrame(() => setAt(d));
    });
    return () => cancelAnimationFrame(id);
  }, [d, at]);
  return (
    <span className="odo-d">
      <span className="odo-strip" style={{ transform: `translateY(${-at * 10}%)` }}>
        {"0123456789".split("").map((n) => <span key={n}>{n}</span>)}
      </span>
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

/**
 * A short burst of confetti from a point on screen, on a canvas that removes itself.
 * Ignores the OS reduced-motion preference: it only runs when "完成仪式" is switched on.
 */
export function confetti(x: number, y: number) {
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
