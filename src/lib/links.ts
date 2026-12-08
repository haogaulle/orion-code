/** Links in agent replies: web pages, or code locations such as `D:/repo/src/a.ts#L12`. */

export type LinkTarget =
  | { kind: "web"; url: string }
  | { kind: "file"; path: string; line?: number; endLine?: number; col?: number }
  | { kind: "none" };

const WIN_ABS = /^[a-z]:[\\/]/i;

function decode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

const num = (s?: string) => (s ? Number(s) : undefined);

export function classifyHref(raw: string): LinkTarget {
  // Drop a markdown link title: `path "title"`.
  let href = raw.trim().replace(/\s+"[^"]*"$/, "");
  if (href.startsWith("<") && href.endsWith(">")) href = href.slice(1, -1).trim();
  if (!href || href.startsWith("#")) return { kind: "none" };
  if (/^(https?:\/\/|mailto:)/i.test(href)) return { kind: "web", url: href };

  if (/^file:/i.test(href)) href = href.replace(/^file:(\/\/(localhost)?)?/i, "");
  // Any other scheme (but not a Windows drive letter) is not ours to open.
  else if (/^[a-z][a-z0-9+.-]+:/i.test(href) && !WIN_ABS.test(href)) return { kind: "none" };

  let line: number | undefined;
  let endLine: number | undefined;
  let col: number | undefined;

  // `#L12`, `#L12C3`, `#L12:3`, `#L12-L20`, `#L12-20`, `#12-20`
  const hash = href.indexOf("#");
  if (hash >= 0) {
    const m = /^L?(\d+)(?:[C:](\d+))?(?:-L?(\d+)(?:[C:]\d+)?)?$/i.exec(href.slice(hash + 1));
    if (m) [line, col, endLine] = [num(m[1]), num(m[2]), num(m[3])];
    href = href.slice(0, hash);
  }
  href = decode(href);
  // `/D:/repo/...` (file URL form) -> `D:/repo/...`
  if (/^[\\/][a-z]:[\\/]/i.test(href)) href = href.slice(1);
  // `:12`, `:12:3`, `:12-20`, `:12:3-20:5` (after the drive letter, if any)
  if (line === undefined) {
    const m = /:(\d+)(?::(\d+))?(?:-(\d+)(?::\d+)?)?$/.exec(href);
    if (m && m.index > (WIN_ABS.test(href) ? 2 : 0)) {
      [line, col, endLine] = [num(m[1]), num(m[2]), num(m[3])];
      href = href.slice(0, m.index);
    }
  }
  if (!href.trim()) return { kind: "none" };
  if (line !== undefined && line < 1) line = undefined;
  if (endLine !== undefined && (line === undefined || endLine < line)) endLine = undefined;
  return { kind: "file", path: href, line, endLine, col };
}

export const isAbsPath = (p: string) => WIN_ABS.test(p) || p.startsWith("/") || p.startsWith("\\\\");

/** Resolve `p` against `cwd` and fold `.` / `..`; result uses `/` separators. */
export function resolvePath(cwd: string, p: string): string {
  const full = isAbsPath(p) ? p : `${cwd.replace(/[\\/]+$/, "")}/${p}`;
  const unc = full.startsWith("\\\\") || full.startsWith("//");
  const parts = full.replace(/\\/g, "/").split("/");
  const out: string[] = [];
  parts.forEach((s, i) => {
    if (s === "." || (s === "" && i > 0)) return;
    if (s === ".." && out.length > 1) out.pop();
    else if (s !== "..") out.push(s);
  });
  const joined = out.join("/");
  return unc ? "/" + joined : joined || "/";
}
