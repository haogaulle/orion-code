import { useState } from "react";
import { Icon } from "../components/Icon";
import type { Board, Task } from "../lib/bot";
import { useStore } from "../lib/store";
import type { Scope, SessionMeta } from "../lib/types";
import { timeAgo } from "../lib/util";

export const states: Record<string, string> = {
  queued: "排队中",
  checking: "验收中",
  waiting: "等你回答",
  interrupted: "已中断",
  review: "待核对",
  failed: "执行失败",
  stopped: "已停止",
  done: "本轮结束",
  running: "执行中",
  starting: "启动中",
};

export function taskLabel(task: Task) {
  if (task.batch && task.state === "done" && task.report) return "验收通过";
  if (task.retries && ["running", "starting"].includes(task.state)) return "返工中";
  return states[task.state] ?? "待处理";
}

type Props = {
  tasks: Task[];
  board: Board;
  locateBatch: (batch: number) => void;
  label: (scope: Scope) => string;
  jump: (session: SessionMeta) => void;
  locate: (id: number) => void;
};

export function BotTasks({ tasks, label, jump, locate, board, locateBatch }: Props) {
  const [page, setPage] = useState(20);
  const [query, setQuery] = useState("");
  const sessions = useStore((s) => s.sessions);
  const byId = new Map(sessions.map((s) => [s.id, s]));
  const attention: Task[] = [];
  const active: Task[] = [];
  const ended: Task[] = [];
  const plans = new Map<number, NonNullable<Board["steps"]>>();
  for (const step of board.steps ?? []) {
    if (!plans.has(step.batch)) plans.set(step.batch, []);
    plans.get(step.batch)!.push(step);
  }
  const membersByBatch = new Map<number, Task[]>();
  for (const t of tasks) {
    if (!t.batch) continue;
    if (!membersByBatch.has(t.batch)) membersByBatch.set(t.batch, []);
    membersByBatch.get(t.batch)!.push(t);
  }
  const names = new Map(board.chat.map((c) => [c.id, c.message]));
  const deliveries = new Map(board.batches?.map((b) => [b.conversation, b]));
  const groups = Array.from(plans, ([batch, steps]) => {
    const members = membersByBatch.get(batch) ?? [];
    const delivery = deliveries.get(batch);
    const passed = members.filter((t) => t.state === "done" && t.report).length;
    const detached = steps.every((s) => s.state === "detached" || s.state === "stopped");
    const complete = detached || (passed === steps.length && (steps.length === 1 || delivery?.state === "done"));
    const needs =
      delivery?.state === "review" ||
      steps.some(
        (s) => ["error", "paused", "stopped"].includes(s.state) || (s.task && !members.some((t) => t.id === s.task)),
      ) ||
      members.some((t) => ["failed", "interrupted", "review", "waiting", "stopped"].includes(t.state));
    const name = names.get(batch) || steps[0].goal;
    return { batch, members, passed, complete, needs, name, detached, total: steps.length };
  })
    .reverse()
    .sort((a, b) => Number(b.needs) - Number(a.needs));
  const open = groups.filter((g) => !g.complete);
  const closed = groups.filter((g) => g.complete);
  // The snapshot is newest first. Keep that order within each group.
  for (const task of tasks) {
    if (task.batch && plans.has(task.batch)) continue;
    if (task.state === "done" || task.state === "stopped") ended.push(task);
    else if (task.state === "checking" || task.state === "running" || task.state === "starting") active.push(task);
    else attention.push(task);
  }
  const matches = (s: string) => s.toLowerCase().includes(query.trim().toLowerCase());
  const archived = closed.filter((g) => matches(g.name) || g.members.some((t) => matches("T" + t.id + " " + t.goal)));
  const past = ended.filter((t) => matches("T" + t.id + " " + t.goal));
  function row(task: Task) {
    const session = byId.get(task.sid);
    const scope = session ? label(session.scope) : "正在同步会话…";
    return (
      <li className="bot-task" key={task.id}>
        <button className="bot-locate" title={`在对话中定位 T${task.id}\n${task.goal}`} onClick={() => locate(task.id)}>
          <span className="bot-row">
            <span className={"bot-state " + task.state}>{taskLabel(task)}</span>
            <small>{timeAgo(task.updated)}</small>
          </span>
          <span className="bot-goal">{task.goal}</span>
          <small className="ellipsis" title={scope}>
            T{task.id} · {scope}
          </small>
        </button>
        <button
          className="icon-btn"
          disabled={!session}
          title={`打开 T${task.id} 的会话`}
          onClick={() => session && jump(session)}
        >
          <Icon name="chevron" />
        </button>
      </li>
    );
  }

  function group(g: (typeof groups)[number]) {
    return (
      <details key={g.batch} className="nova-group">
        <summary>
          <span>{g.name}</span>
          <small>
            {g.detached ? "已结束跟进" : g.complete ? "已交付" : g.needs ? "需核对" : "进行中"} · {g.passed}/{g.total}
          </small>
        </summary>
        <button className="btn sm ghost" onClick={() => locateBatch(g.batch)}>
          查看计划与验收
        </button>
        <ul>{g.members.map(row)}</ul>
      </details>
    );
  }
  return (
    <aside className="bot-tasks" aria-label="跟进任务">
      <div className="bot-task-heading row">
        <Icon name="workspace" />
        跟进任务
        <span className="badge">{open.length + attention.length + active.length}</span>
      </div>
      <div className="bot-task-scroll">
        {open.map(group)}
        {!!attention.length && (
          <>
            <h4>需要处理</h4>
            <ul>{attention.map(row)}</ul>
          </>
        )}
        {!!active.length && (
          <>
            <h4>进行中</h4>
            <ul>{active.map(row)}</ul>
          </>
        )}
        {!open.length && !attention.length && !active.length && (
          <div className="bot-tasks-empty">
            <Icon name={ended.length + closed.length ? "check" : "chat"} size={22} />
            <b>{ended.length + closed.length ? "所有任务已结束" : "暂无跟进任务"}</b>
            {!ended.length && !closed.length && <span>向 Nova 描述需求，或在已有会话中点击「交给 Nova」。</span>}
          </div>
        )}
        {!!(ended.length + closed.length) && (
          <details>
            <summary>已结束 · {ended.length + closed.length}</summary>
            <input
              type="search"
              aria-label="搜索已结束任务"
              placeholder="搜索需求或任务编号"
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setPage(20);
              }}
            />
            {archived.slice(0, page).map(group)}
            <ul>{past.slice(0, Math.max(0, page - archived.length)).map(row)}</ul>
            {!archived.length && !past.length && <small>未找到匹配任务</small>}
            {archived.length + past.length > page && (
              <button className="btn sm ghost" onClick={() => setPage(page + 20)}>
                显示更多已结束任务
              </button>
            )}
          </details>
        )}
      </div>
    </aside>
  );
}
