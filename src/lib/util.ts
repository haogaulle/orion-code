export function errMsg(e: unknown): string {
  if (typeof e === "string") return e;
  if (e && typeof e === "object" && "message" in e) return String((e as any).message);
  return String(e);
}

export function timeAgo(ms: number): string {
  const s = Math.floor((Date.now() - ms) / 1000);
  if (s < 60) return "刚刚";
  if (s < 3600) return `${Math.floor(s / 60)} 分钟前`;
  if (s < 86400) return `${Math.floor(s / 3600)} 小时前`;
  if (s < 86400 * 30) return `${Math.floor(s / 86400)} 天前`;
  return new Date(ms).toLocaleDateString();
}

export function fmtDate(sec: number): string {
  const d = new Date(sec * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

export function baseName(p: string): string {
  const parts = p.replace(/\\/g, "/").split("/").filter(Boolean);
  return parts[parts.length - 1] ?? p;
}

export function normPath(p: string): string {
  return p.replace(/\\/g, "/").replace(/\/+$/, "");
}

export const samePath = (a: string, b: string) => normPath(a) === normPath(b);

/** Path of `p` relative to `root` if inside it, else null. */
export function relTo(root: string, p: string): string | null {
  const r = normPath(root);
  const n = normPath(p);
  const ci = navigator.userAgent.includes("Windows");
  const [a, b] = ci ? [r.toLowerCase(), n.toLowerCase()] : [r, n];
  if (b === a) return "";
  if (b.startsWith(a + "/")) return n.slice(r.length + 1);
  return null;
}

/** Normalise a relative working directory inside a worktree (`""` for root), or null if absolute or escaping via `..`. */
export function cleanRelWorkDir(raw: string): string | null {
  const c = raw.trim().replace(/\\/g, "/");
  if (c.startsWith("/") || /^[a-z]:/i.test(c)) return null;
  const parts: string[] = [];
  for (const p of c.split("/")) {
    if (!p || p === ".") continue;
    if (p === "..") return null;
    parts.push(p);
  }
  return parts.join("/");
}

/** Join a worktree root with its optional relative working directory. */
export function effectiveWorkDir(root: string, workDir?: string | null): string {
  const rel = workDir?.trim().replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
  return rel ? `${normPath(root)}/${rel}` : normPath(root);
}

/** Join a worktree root with its list of configured working directories (returns `[root]` when empty). */
export function effectiveWorkDirs(root: string, workDirs?: string[] | null): string[] {
  const list = (workDirs ?? []).filter((d) => d.trim().length > 0);
  return list.length ? list.map((d) => effectiveWorkDir(root, d)) : [normPath(root)];
}

/** Primary effective working directory (first configured directory, or `root` when empty). */
export function primaryWorkDir(root: string, workDirs?: string[] | null): string {
  const first = (workDirs ?? []).find((d) => d.trim().length > 0);
  return effectiveWorkDir(root, first);
}

/**
 * Compute unique, readable single-segment labels for a list of normalised relative directories.
 * Matches backend `worktrees::dir_labels` identically so virtual mount names stay in sync.
 */
export function workDirLabels(dirs: string[]): string[] {
  const segs = dirs.map((d) => d.split("/").filter(Boolean));
  const depth = segs.map(() => 1);
  const make = (i: number, d: number) => {
    const s = segs[i];
    const take = Math.min(d, s.length);
    return s.slice(s.length - take).join("-") || "dir";
  };
  for (;;) {
    const cands = segs.map((_, i) => make(i, depth[i]).toLowerCase());
    let grew = false;
    for (let i = 0; i < segs.length; i++) {
      if (depth[i] < segs[i].length && cands.some((c, j) => j !== i && c === cands[i])) {
        depth[i] += 1;
        grew = true;
      }
    }
    if (!grew) break;
  }
  const used: string[] = [];
  const out: string[] = [];
  for (let i = 0; i < segs.length; i++) {
    const base = make(i, depth[i]);
    let name = base;
    if (used.some((u) => u.toLowerCase() === name.toLowerCase())) {
      let n = 2;
      while (used.some((u) => u.toLowerCase() === `${base}-${n}`.toLowerCase())) n++;
      name = `${base}-${n}`;
    }
    used.push(name);
    out.push(name);
  }
  return out;
}

/** Compact display summary for configured working directories (e.g. `services/payment +2`). */
export function formatWorkDirsSummary(workDirs?: string[] | null): string {
  const list = workDirs ?? [];
  if (list.length === 0) return "";
  if (list.length === 1) return list[0];
  return `${list[0]} +${list.length - 1}`;
}

export const GRAPH_COLORS = [
  "#7aa2ff", "#f7768e", "#9ece6a", "#e0af68", "#bb9af7", "#2ac3de", "#ff9e64", "#73daca", "#c0caf5", "#db4b4b",
];

export function graphColor(i: number): string {
  return GRAPH_COLORS[i % GRAPH_COLORS.length];
}

export const STATUS_LETTER: Record<string, string> = {
  added: "A", modified: "M", deleted: "D", renamed: "R", untracked: "U", conflicted: "!", copied: "C",
};

export function uid(): string {
  return Math.random().toString(36).slice(2, 10);
}
