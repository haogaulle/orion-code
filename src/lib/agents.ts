import type { AgentKind, Settings } from "./types";

export const AGENT_KINDS: readonly AgentKind[] = ["claude", "codex", "antigravity"] as const;

export const AGENT_LABEL: Record<AgentKind, string> = {
  claude: "Claude Code",
  codex: "Codex",
  antigravity: "Antigravity",
};

export const AGENT_SHORT: Record<AgentKind, string> = {
  claude: "Claude",
  codex: "Codex",
  antigravity: "Antigravity",
};

export const AGENT_BIN_KEY: Record<AgentKind, "claudeBin" | "codexBin" | "antigravityBin"> = {
  claude: "claudeBin",
  codex: "codexBin",
  antigravity: "antigravityBin",
};

export const AGENT_MODEL_KEY: Record<AgentKind, "claudeModel" | "codexModel" | "antigravityModel"> = {
  claude: "claudeModel",
  codex: "codexModel",
  antigravity: "antigravityModel",
};

export const AGENT_EFFORT_KEY: Record<AgentKind, "claudeEffort" | "codexEffort" | "antigravityEffort"> = {
  claude: "claudeEffort",
  codex: "codexEffort",
  antigravity: "antigravityEffort",
};

export const AGENT_FAST_KEY: Record<AgentKind, "claudeFast" | "codexFast" | "antigravityFast"> = {
  claude: "claudeFast",
  codex: "codexFast",
  antigravity: "antigravityFast",
};

export function isAgentKind(value: string | null | undefined): value is AgentKind {
  return value === "claude" || value === "codex" || value === "antigravity";
}

export function resolveAgent(value: string | null | undefined, fallback: AgentKind = "claude"): AgentKind {
  return isAgentKind(value) ? value : fallback;
}

export function defaultAgentOf(settings: Pick<Settings, "defaultAgent"> | null | undefined): AgentKind {
  return resolveAgent(settings?.defaultAgent, "claude");
}
