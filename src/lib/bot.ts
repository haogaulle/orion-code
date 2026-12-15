import { invoke } from "@tauri-apps/api/core";
import type { Scope } from "./types";

export type BotCommand =
  | { op: "snapshot" }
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
  requests: { id: number; task: number | null; channel: string; prompt: string; at: number }[];
}

export const bot = <T = void>(cmd: BotCommand) => invoke<T>("bot_command", { cmd });
