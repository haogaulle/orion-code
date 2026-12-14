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

/** Join a worktree root with its optional relative working directory. */
export function effectiveWorkDir(root: string, workDir?: string | null): string {
  const rel = workDir?.trim().replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
  return rel ? `${normPath(root)}/${rel}` : normPath(root);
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
