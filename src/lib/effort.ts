import { useEffect, useState } from "react";
import { api } from "./api";
import type { AgentKind, EffortList } from "./types";

const NAMES: Record<string, string> = { minimal: "最少", low: "低", medium: "中", high: "高", xhigh: "超高", max: "最大" };

/** Display name of an effort level ("high" -> "高"); unknown levels as given. */
export function effortName(id: string | null | undefined): string {
  return id ? NAMES[id] ?? id : "—";
}

/** The effort new sessions of `agent` start with, from Settings. */
export function defaultEffortOf(settings: { claudeEffort?: string; codexEffort?: string } | null | undefined, agent: AgentKind): string {
  return (agent === "codex" ? settings?.codexEffort : settings?.claudeEffort) || "medium";
}

/** Whether new sessions of `agent` start in fast mode, from Settings. */
export function defaultFastOf(settings: { claudeFast?: boolean; codexFast?: boolean } | null | undefined, agent: AgentKind): boolean {
  return !!(agent === "codex" ? settings?.codexFast : settings?.claudeFast);
}

/** Levels `model` offers ("" = the CLI's default model), asked once per app run (or on refresh). */
const cache = new Map<string, Promise<EffortList>>();
export function useEffortList(agent: AgentKind, model: string) {
  const [list, setList] = useState<EffortList | null>(null);
  const [tick, setTick] = useState(0);
  const key = `${agent}\n${model}`;
  useEffect(() => {
    let live = true;
    let p = cache.get(key);
    if (!p) {
      p = api.agentEfforts(agent, model, tick > 0).catch((e) => ({ levels: [], source: "", error: String(e) }));
      cache.set(key, p);
    }
    setList(null);
    p.then((l) => live && setList(l));
    return () => {
      live = false;
    };
  }, [key, tick]);
  const refresh = () => {
    for (const k of [...cache.keys()]) if (k.startsWith(`${agent}\n`)) cache.delete(k);
    setTick((t) => t + 1);
  };
  return { list, loading: list === null, refresh };
}
