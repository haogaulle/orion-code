import { create } from "zustand";

/** A file shown read-only in the side panel of a chat, e.g. from a link in a reply. */
export interface PreviewTarget {
  /** Absolute path. */
  path: string;
  line?: number;
  endLine?: number;
  col?: number;
  /** Bumped on every request, so asking for the same file again still jumps. */
  n: number;
}

interface PreviewState {
  /** Keyed by scope key. */
  byScope: Record<string, PreviewTarget | undefined>;
  open: (key: string, t: Omit<PreviewTarget, "n">) => void;
  close: (key: string) => void;
}

let seq = 0;
export const usePreview = create<PreviewState>((set, get) => ({
  byScope: {},
  open: (key, t) => set({ byScope: { ...get().byScope, [key]: { ...t, n: ++seq } } }),
  close: (key) => set({ byScope: { ...get().byScope, [key]: undefined } }),
}));

export const isMarkdown = (path: string) => /\.(md|markdown|mdx|mdown|mkd)$/i.test(path);

/** Folder of an absolute path ("D:/a/b.md" -> "D:/a", "D:/b.md" -> "D:/", "/b" -> "/"). */
export function dirOf(path: string): string {
  const p = path.replace(/\\/g, "/");
  const i = p.lastIndexOf("/");
  if (i < 0) return ".";
  const d = p.slice(0, i);
  return d === "" ? "/" : /^[a-z]:$/i.test(d) ? d + "/" : d;
}
