import { useSyncExternalStore } from "react";
import type { ThemePref } from "./types";

export type ResolvedTheme = "light" | "dark";

export const THEME_KEY = "orion.theme";

const lightQuery = window.matchMedia("(prefers-color-scheme: light)");
const listeners = new Set<() => void>();

export function normalizeTheme(v: unknown): ThemePref {
  return v === "dark" || v === "light" ? v : "system";
}

function readCachedPref(): ThemePref {
  try {
    return normalizeTheme(localStorage.getItem(THEME_KEY));
  } catch {
    return "system";
  }
}

function resolve(p: ThemePref): ResolvedTheme {
  if (p === "dark" || p === "light") return p;
  return lightQuery.matches ? "light" : "dark";
}

let pref: ThemePref = readCachedPref();
let resolved: ResolvedTheme = resolve(pref);

function applyDom(r: ResolvedTheme) {
  document.documentElement.dataset.theme = r;
  document.documentElement.style.colorScheme = r;
}

// Ensure the DOM matches immediately on module load.
applyDom(resolved);

function notify() {
  for (const cb of listeners) cb();
}

lightQuery.addEventListener("change", () => {
  if (pref !== "system") return;
  const next = resolve(pref);
  if (next === resolved) return;
  resolved = next;
  applyDom(resolved);
  notify();
});

/** Update the active theme preference (and cache it for flash-free startup). */
export function setThemePref(next: ThemePref | string | undefined, persistCache = true) {
  const clean = normalizeTheme(next);
  const nextResolved = resolve(clean);
  if (persistCache) {
    try {
      localStorage.setItem(THEME_KEY, clean);
    } catch {
      /* ignore */
    }
  }
  const changed = clean !== pref || nextResolved !== resolved;
  pref = clean;
  resolved = nextResolved;
  applyDom(resolved);
  if (changed) notify();
}

export function getThemePref(): ThemePref {
  return pref;
}

export function getResolvedTheme(): ResolvedTheme {
  return resolved;
}

export function subscribeTheme(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

export function useThemePref(): ThemePref {
  return useSyncExternalStore(subscribeTheme, getThemePref);
}

export function useResolvedTheme(): ResolvedTheme {
  return useSyncExternalStore(subscribeTheme, getResolvedTheme);
}
