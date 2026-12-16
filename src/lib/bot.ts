import { invoke } from "@tauri-apps/api/core";
import type { Scope } from "./types";

export type BotCommand =
  | { op: "snapshot"; revision?: string; limit?: number }
  | { op: "step"; batch: number; seq: number; action: string }
  | { op: "chat"; message: string; agent: string; model: string; edit: boolean; policy: Policy }
  | { op: "knowledge"; id: number; accept: boolean }
  | { op: "quiet"; channel: string; start: number; end: number }
  | { op: "auto"; channel: string; enabled: boolean }
  | { op: "background"; enabled: boolean }
  | { op: "follow"; sid: string }
  | { op: "assign"; id: number; scope: Scope; agent: string }
  | { op: "start"; agent: string; goal: string; scope: Scope }
  | { op: "remember"; scope: Scope | null; name: string; value: string }
  | { op: "note"; id: number; text: string }
  | { op: "forgetTask" | "forget" | "accept" | "reject"; id: number }
  | { op: "install"; exe: string; script: string }
  | { op: "connect" | "disconnect" | "pair" | "remove"; channel: string }
  | { op: "confirm"; channel: string; peer: string }
  | { op: "share"; channel: string; task: number; text: string }
  | { op: "grant"; channel: string; task: number; enabled: boolean };

export interface Task {
  id: number;
  sid: string;
  goal: string;
  note: string;
  state: string;
  updated: number;
  managed: number;
  batch?: number | null;
  retries?: number | null;
  report?: string | null;
}
export type Policy = {
  workers?: Record<string, { agent: string; model: string }>;
  tokenLimit?: number;
  reviewer: string;
  model: string;
  parallel: number;
  budget: number;
  preset?: string;
  testWorkspace?: string;
};
export type Step = {
  batch: number;
  seq: number;
  workspace: string;
  goal: string;
  edit: number;
  task: number | null;
  state: string;
  reason: string;
  agent?: string;
  model?: string;
  im?: number;
  corrections: number;
  needs: string | null;
};
export interface Board {
  more?: boolean;
  revision?: string;
  steps?: Step[];
  policies?: (Policy & { batch: number; launches: number })[];
  attempts?: {
    conversation: number;
    task: number;
    turn: string;
    sid: string;
    goal: string;
    outcome: string;
    report: string;
    at: number;
  }[];
  conclusions?: { conversation: number; revision: number; state: string; summary: string; at: number }[];
  batches?: { conversation: number; expected: number; state?: string | null; summary?: string | null }[];
  chat: { id: number; message: string; reply: string | null; at: number }[];
  links: { conversation: number; task: number }[];
  branches: { id: number; task: number; path: string; source: string; branch: string; repo: string; base: string }[];
  operations: {
    id: string;
    task: number;
    path: string;
    kind: string;
    state: string;
    summary: string;
    at: number;
    fingerprint: string;
  }[];
  quiet: { channel: string; start: number; end: number }[];
  auto: { channel: string }[];
  background: boolean;
  tray: boolean;
  knowledge: {
    id: number;
    task: number;
    sid: string;
    scope: string;
    name: string;
    value: string;
    state: "pending" | "active" | "superseded" | "expired";
    previous?: string;
    at: number;
  }[];
  tasks: Task[];
  history: { task: number; turn: string; sid: string; state: string; at: number }[];
  memory: { id: number; scope: string; name: string; value: string; updated: number }[];
  channels: {
    id: string;
    exe: string;
    script: string;
    approved: number;
    code?: string;
    peer?: string;
    expires?: number;
    uncertain: number;
  }[];
  status: Record<string, string>;
  grants: { channel: string; task: number }[];
  requests: {
    id: number;
    task: number | null;
    channel: string;
    prompt: string;
    at: number;
  }[];
}

export const bot = <T = void>(cmd: BotCommand) => invoke<T>("bot_command", { cmd });
