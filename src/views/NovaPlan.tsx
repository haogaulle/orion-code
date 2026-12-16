import { useState } from "react";
import { bot, type Board, type Step, type Policy } from "../lib/bot";
import { run, useStore } from "../lib/store";
import { AGENT_KINDS, AGENT_LABEL } from "../lib/agents";
import { taskLabel } from "./BotTasks";

export const defaultPolicy: Policy = { reviewer: "", model: "", parallel: 2, budget: 0 };

export function NovaPolicy({
  value,
  change,
  disabled,
  edit,
}: {
  edit: boolean;
  value: Policy;
  change: (v: Policy) => void;
  disabled: boolean;
}) {
  const workspaces = useStore((s) => s.workspaces);
  const [workspace, selectWorkspace] = useState("");
  const worker = value.workers?.[workspace];
  function setWorker(agent: string, model = "") {
    const workers = { ...value.workers };
    if (agent) workers[workspace] = { agent, model };
    else delete workers[workspace];
    change({ ...value, workers });
  }
  return (
    <details className="nova-policy">
      <summary>
        执行设置 · 并发 {value.parallel} · {value.reviewer ? "指定验收模型" : "自动验收"}
        {!!Object.keys(value.workers ?? {}).length && " · 自定义分派 " + Object.keys(value.workers ?? {}).length}
      </summary>
      <fieldset disabled={disabled}>
        <label>
          验收 Agent
          <select value={value.reviewer} onChange={(e) => change({ ...value, reviewer: e.target.value, model: "" })}>
            <option value="">跟随执行 Agent</option>
            {AGENT_KINDS.map((a) => (
              <option value={a} key={a}>
                {AGENT_LABEL[a]}
              </option>
            ))}
          </select>
        </label>
        {value.reviewer && (
          <label>
            验收模型
            <input
              maxLength={128}
              placeholder="该 Agent 的默认模型"
              value={value.model}
              onChange={(e) => change({ ...value, model: e.target.value })}
            />
          </label>
        )}
        <label>
          并发步骤
          <select value={value.parallel} onChange={(e) => change({ ...value, parallel: Number(e.target.value) })}>
            {[1, 2, 3, 4].map((n) => (
              <option key={n}>{n}</option>
            ))}
          </select>
        </label>
        <label>
          执行次数上限
          <select value={value.budget} onChange={(e) => change({ ...value, budget: Number(e.target.value) })}>
            <option value={0}>每步最多 3 次</option>
            {[3, 6, 12, 24, 48].map((n) => (
              <option key={n}>{n}</option>
            ))}
          </select>
        </label>
        <label>
          执行 Token 上限
          <select
            value={value.tokenLimit ?? 0}
            onChange={(e) => change({ ...value, tokenLimit: Number(e.target.value) })}
          >
            <option value={0}>不限制</option>
            {[50000, 100000, 500000, 1000000].map((n) => (
              <option key={n} value={n}>
                {n.toLocaleString()}
              </option>
            ))}
          </select>
        </label>
        <small>每次启动前检查执行会话已报告的累计用量。并行或正在运行的步骤可能超出上限。</small>
        <label>
          按工作区分派
          <select value={workspace} onChange={(e) => selectWorkspace(e.target.value)}>
            <option value="">选择工作区</option>
            {workspaces.map((w) => (
              <option key={w.id} value={w.id}>
                {w.name}
                {value.workers?.[w.id] ? " · " + value.workers[w.id].agent : ""}
              </option>
            ))}
          </select>
        </label>
        {workspace && (
          <label>
            执行 Agent
            <select aria-label="执行 Agent" value={worker?.agent ?? ""} onChange={(e) => setWorker(e.target.value)}>
              <option value="">跟随本次对话</option>
              {AGENT_KINDS.map((a) => (
                <option value={a} key={a}>
                  {AGENT_LABEL[a]}
                </option>
              ))}
            </select>
          </label>
        )}
        {worker && (
          <label>
            执行模型
            <input
              value={worker.model}
              placeholder="该 Agent 的默认模型"
              maxLength={128}
              onChange={(e) => setWorker(worker.agent, e.target.value)}
            />
          </label>
        )}
        {edit && (
          <label>
            本次独立复测
            <select
              value={value.preset || ""}
              onChange={(e) => change({ ...value, preset: e.target.value, testWorkspace: "" })}
            >
              <option value="">仅核对执行证据与 Git 差异</option>
              <option value="node">npm test</option>
              <option value="rust">cargo test --locked</option>
              <option value="go">go test ./...</option>
              <option value="python">Python unittest</option>
            </select>
          </label>
        )}
        {edit && value.preset && (
          <>
            <label>
              可信工作区
              <select
                value={value.testWorkspace || ""}
                onChange={(e) => change({ ...value, testWorkspace: e.target.value })}
              >
                <option value="">请选择单目录工作区</option>
                {workspaces.map((w) => (
                  <option key={w.id} value={w.id}>
                    {w.name}
                  </option>
                ))}
              </select>
            </label>
            <small>仅选择你信任的项目。每轮编辑后在本机独立运行该命令，项目代码可以访问本机环境。最长 10 分钟。</small>
          </>
        )}
        <small>含返工，不含规划和验收。验收会读取任务记录和范围内的变更，所选 Agent 会收到这些内容。</small>
      </fieldset>
    </details>
  );
}

export function NovaPlan({ board, batch, refresh }: { board: Board; batch: number; refresh: () => Promise<void> }) {
  const workspaces = useStore((s) => s.workspaces);
  const sessions = useStore((s) => s.sessions);
  const [busy, setBusy] = useState(false);
  const steps = board.steps?.filter((s) => s.batch === batch) ?? [];
  const attempts = board.attempts?.filter((a) => a.conversation === batch) ?? [];
  const conclusions = board.conclusions?.filter((c) => c.conversation === batch) ?? [];
  const policy = board.policies?.find((p) => p.batch === batch);
  if (!steps.length && !attempts.length && !conclusions.length) return null;
  const sessionIds = new Set([
    ...attempts.map((a) => a.sid),
    ...board.tasks.filter((t) => t.batch === batch).map((t) => t.sid),
  ]);
  const measured = sessions.filter((m) => sessionIds.has(m.id));
  const tokens = measured.reduce((n, m) => n + m.inputTokens + m.outputTokens, 0);
  const cost = measured.reduce((n, m) => n + m.costUsd, 0);
  function action(step: Step, op: string, label: string) {
    return (
      <button
        className="btn sm ghost"
        disabled={busy}
        onClick={async () => {
          setBusy(true);
          try {
            await run(() => bot({ op: "step", batch, seq: step.seq, action: op }));
            await refresh();
          } finally {
            setBusy(false);
          }
        }}
      >
        {label}
      </button>
    );
  }
  return (
    <div className="nova-plan" data-batch={batch} tabIndex={-1}>
      {policy && (
        <small>
          已启动 {policy.launches}/{policy.budget} 次 · 并发 {policy.parallel}
          {tokens > 0 && " · 会话累计 " + tokens.toLocaleString() + " tokens"}
          {cost > 0 && " · 已报告 $" + cost.toFixed(2)}
        </small>
      )}
      {policy && steps.length > 0 && (
        <div className="bot-actions">
          {!!policy.tokenLimit && <small>上限 {policy.tokenLimit.toLocaleString()} tokens</small>}
          {!!policy.tokenLimit &&
            policy.tokenLimit < 100000000 &&
            steps.some((s) => s.state === "error" && s.reason.includes("Token")) &&
            action(steps[0], "extend", "上限翻倍并重试")}
          {steps.filter((s) => s.state === "pending").length > 1 && action(steps[0], "pauseAll", "暂停全部排队步骤")}
          {steps.filter((s) => s.state === "paused").length > 1 && action(steps[0], "resumeAll", "继续全部暂停步骤")}
        </div>
      )}
      {steps.map((s) => {
        const task = board.tasks.find((t) => t.id === s.task && t.batch === batch);
        const needs = (s.needs || "").split(",").filter(Boolean);
        const waiting = needs.filter((n) => {
          const parent = steps.find((x) => x.seq === Number(n));
          return !board.tasks.some((t) => t.id === parent?.task && t.batch === batch && t.state === "done" && t.report);
        });
        const status =
          s.state === "paused"
            ? "暂停"
            : s.state === "error"
              ? "启动受阻"
              : s.state === "stopped"
                ? "已取消"
                : s.state === "pending"
                  ? waiting.length
                    ? "等待步骤 " + waiting.join("、")
                    : "排队中"
                  : task
                    ? taskLabel(task)
                    : "已移交或停止跟进";
        return (
          <div className="nova-step" key={s.seq}>
            <div className="bot-row">
              <b>
                {s.seq} · {workspaces.find((w) => w.id === s.workspace)?.name ?? s.workspace}
              </b>
              <span>{status}</span>
            </div>
            <div>{s.goal}</div>
            <div className="bot-actions">
              <small>
                {s.edit ? "可编辑" : "只读"}
                {s.agent && " · " + s.agent + (s.model ? " / " + s.model : "")}
                {needs.length > 0 && " · 依赖 " + needs.join("、")}
                {s.corrections > 0 && " · 跨区纠偏"}
              </small>
              {s.state === "pending" && (
                <>
                  {action(s, "pause", "暂停")}
                  {action(s, "stop", "取消步骤")}
                </>
              )}
              {s.state === "paused" && action(s, "resume", "继续")}
              {s.state === "error" && action(s, "retry", "重试启动")}
              {!s.im &&
                s.state === "sent" &&
                task &&
                ["failed", "interrupted", "review"].includes(task.state) &&
                (task.retries ?? 0) < 2 &&
                action(s, "recover", "确认恢复执行")}
            </div>
            {s.reason && <small>{s.reason}</small>}
          </div>
        );
      })}
      {(!!attempts.length || !!conclusions.length) && (
        <details>
          <summary>
            验收历史 · {attempts.length} 条记录 · {conclusions.length} 版汇总
          </summary>
          {conclusions.map((c) => (
            <p key={c.revision}>
              <b>
                第 {c.revision} 版 · {c.state === "done" ? "通过" : "需核对"}
              </b>
              <br />
              {c.summary}
            </p>
          ))}
          {attempts.map((a) => (
            <p key={a.turn + a.outcome}>
              <b>
                T{a.task} · {new Date(a.at).toLocaleString()} ·{" "}
                {a.outcome === "done"
                  ? "通过"
                  : a.outcome === "retry"
                    ? "返工"
                    : a.outcome === "stopped"
                      ? "停止"
                      : a.outcome === "failed"
                        ? "执行失败"
                        : a.outcome === "interrupted"
                          ? "中断"
                          : "需核对"}
              </b>
              <br />
              {a.goal}
              <br />
              {a.report}
            </p>
          ))}
        </details>
      )}
    </div>
  );
}
