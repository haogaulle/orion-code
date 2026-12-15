import { useState, useEffect } from "react";
import type { AgentKind, ModelList } from "./types";
import { api } from "./api";

/** The models the agent's configured provider offers, asked once per app run (or on refresh). */
const modelListCache: Partial<Record<AgentKind, Promise<ModelList>>> = {};
export function useModelList(agent: AgentKind) {
  const [list, setList] = useState<ModelList | null>(null);
  const [loading, setLoading] = useState(false);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    let live = true;
    const p = (modelListCache[agent] ??= api
      .agentModels(agent, tick > 0)
      .catch((e) => ({ models: [], source: "", error: String(e) })));
    setList(null);
    setLoading(true);
    p.then((l) => {
      if (live) {
        setList(l);
        setLoading(false);
      }
    });
    return () => {
      live = false;
    };
  }, [agent, tick]);
  const refresh = () => {
    delete modelListCache[agent];
    setTick((t) => t + 1);
  };
  return { list, loading, refresh };
}
