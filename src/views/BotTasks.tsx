import { Icon } from "../components/Icon";
import type { Task } from "../lib/bot";
import { useStore } from "../lib/store";
import type { Scope, SessionMeta } from "../lib/types";
import { timeAgo } from "../lib/util";

export const states: Record<string, string> = {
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
  label: (scope: Scope) => string;
  jump: (session: SessionMeta) => void;
  locate: (id: number) => void;
};

export function BotTasks({ tasks, label, jump, locate }: Props) {
  const sessions = useStore((s) => s.sessions);
  const byId = new Map(sessions.map((s) => [s.id, s]));
  const attention: Task[] = [];
  const active: Task[] = [];
  const ended: Task[] = [];
  // The snapshot is newest first. Keep that order within each group.
  for (const task of tasks) {
    if (task.state === "done" || task.state === "stopped") ended.push(task);
    else if (task.state === "checking" || task.state === "running" || task.state === "starting") active.push(task);
    else attention.push(task);
  }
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
          <small className="ellipsis" title={scope}>T{task.id} · {scope}</small>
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

  return (
    <aside className="bot-tasks" aria-label="跟进任务">
      <div className="bot-task-heading row">
        <Icon name="workspace" />
        跟进任务
        <span className="badge">{attention.length + active.length}</span>
      </div>
      <div className="bot-task-scroll">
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
        {!attention.length && !active.length && (
          <div className="bot-tasks-empty">
            <Icon name={ended.length ? "check" : "chat"} size={22} />
            <b>{ended.length ? "所有任务已结束" : "暂无跟进任务"}</b>
            {!ended.length && <span>向 Nova 描述需求，或在已有会话中点击「交给 Nova」。</span>}
          </div>
        )}
        {!!ended.length && (
          <details>
            <summary>已结束 · {ended.length}</summary>
            <ul>{ended.map(row)}</ul>
          </details>
        )}
      </div>
    </aside>
  );
}
