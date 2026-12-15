import { invoke } from "@tauri-apps/api/core";
import type { Scope } from "./types";

export type BotCommand =
  | { op: "snapshot" }
  | { op: "chat"; message: string; agent: string; model: string; edit: boolean }
  | { op: "knowledge"; id: number; accept: boolean }
  | { op: "roomCode" | "roomRemove"; channel: string }
  | { op: "controlCode"; channel: string; tenant: string; chat: string; sender: string }
  | { op: "roomConfirm"; channel: string; peer: string }
  | { op: "roomGrant"; channel: string; task: number; enabled: boolean }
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
}
export interface Board {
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
  rooms: { channel: string; expected?: string; peer?: string; confirmed: number; code?: string; expires?: number }[];
  roomTasks: { channel: string; task: number }[];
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
    state: "pending" | "active" | "superseded";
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
  groupControl: string[];
  status: Record<string, string>;
  grants: { channel: string; task: number }[];
  requests: {
    id: number;
    task: number | null;
    channel: string;
    room?: string;
    prompt: string;
    at: number;
  }[];
}

export const bot = <T = void>(cmd: BotCommand) => invoke<T>("bot_command", { cmd });
