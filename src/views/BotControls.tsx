import { useState } from "react";
import type { Board, BotCommand } from "../lib/bot";
import type { Scope } from "../lib/types";

type Controls = { data: Board; act: (cmd: BotCommand) => Promise<void> };
export function Knowledge({ data, act, label, open }: { label: (s: Scope) => string; open: (sid: string) => void } & Controls) {
  const status = { pending: "待确认", active: "生效中", superseded: "已被替代" };
  return (
    <>
      <h3>项目知识</h3>
      <p>
        在仓库或工作区任务的交接记录中另起一行写「架构：…」「约定：…」或「测试：…」。保存后在此审核。确认会替代同项目同名旧版本，手动项目偏好优先。
      </p>
      {data.knowledge.map((k) => (
        <section key={k.id}>
          <div className="bot-row">
            <b>{k.name}</b>
            <small>
              {status[k.state]} · {label(JSON.parse(k.scope))}
            </small>
          </div>
          <p>{k.value}</p>
          <div className="bot-actions">
            <button className="btn sm ghost" onClick={() => open(k.sid)}>
              来源 T{k.task} · {new Date(k.at).toLocaleDateString()}
            </button>
            {k.state === "pending" && (
              <button className="btn sm primary" onClick={() => act({ op: "knowledge", id: k.id, accept: true })}>
                确认采用
              </button>
            )}
            <button className="btn sm" onClick={() => act({ op: "knowledge", id: k.id, accept: false })}>
              {k.state === "pending" ? "忽略" : "删除此版本"}
            </button>
          </div>
        </section>
      ))}
    </>
  );
}

export function ChannelControls({ data, act, channel }: Controls & { channel: string }) {
  const quiet = data.quiet.find((q) => q.channel === channel);
  const [start, setStart] = useState(quiet?.start ?? 22);
  const [end, setEnd] = useState(quiet?.end ?? 8);
  const room = data.rooms.find((r) => r.channel === channel);
  const valid = (room?.expires ?? 0) > Date.now();
  const grants = data.grants.filter((g) => g.channel === channel);
  const hours = Array.from({ length: 24 }, (_, i) => (
    <option key={i} value={i}>
      {String(i).padStart(2, "0")}:00
    </option>
  ));
  return (
    <div className="bot-channel">
      <label className="check">
        <input
          type="checkbox"
          checked={data.auto.some((a) => a.channel === channel)}
          onChange={(e) => act({ op: "auto", channel, enabled: e.target.checked })}
        />
        启动 OC 时自动连接此插件
      </label>
      <div className="bot-actions">
        <span>免打扰 · {quiet ? quiet.start + " 时至 " + quiet.end + " 时" : "关闭"}</span>
        <select aria-label="免打扰起始时间" value={start} onChange={(e) => setStart(+e.target.value)}>
          {hours}
        </select>
        至
        <select aria-label="免打扰结束时间" value={end} onChange={(e) => setEnd(+e.target.value)}>
          {hours}
        </select>
        <button className="btn sm" disabled={start === end} onClick={() => act({ op: "quiet", channel, start, end })}>
          保存时段
        </button>
        {quiet && (
          <button className="btn sm" onClick={() => act({ op: "quiet", channel, start: 0, end: 0 })}>
            关闭免打扰
          </button>
        )}
      </div>
      <small>使用本机时间。期间跳过主动进度通知，仍可查询状态和接收提问。</small>
      <details open={!!room}>
        <summary>群聊授权 · {room?.confirmed ? "已绑定" : "未绑定"}</summary>
        <p>群内只公开勾选任务的编号与状态。仅已配对账号可以点名 Bot 查询。</p>
        {room?.peer && (
          <p>
            群 ID {JSON.parse(room.peer)[0].chatId} · 租户 {JSON.parse(room.peer)[0].tenantId}
          </p>
        )}
        {room?.code && valid && (
          <p>
            请在 5 分钟内用已配对账号发送 <code>@Bot /oc group {room.code}</code>，然后核对群 ID。
          </p>
        )}
        <div className="bot-actions">
          {!room?.confirmed && (
            <button className="btn sm" onClick={() => act({ op: "roomCode", channel })}>
              生成群聊配对码
            </button>
          )}
          {!!room?.peer && !room.confirmed && valid && (
            <button className="btn sm primary" onClick={() => act({ op: "roomConfirm", channel, peer: room.peer! })}>
              确认此群聊
            </button>
          )}
          {room && (
            <button className="btn sm ghost" onClick={() => act({ op: "roomRemove", channel })}>
              移除群聊授权
            </button>
          )}
        </div>
        {!!room?.confirmed && (
          <>
            <p>{grants.length ? "群内可点名 Bot 发送 /oc inbox 或 /oc status T1。" : "请先在任务详情中授权此私聊。"}</p>
            {grants.map(({ task }) => (
              <label className="check" key={task}>
                <input
                  type="checkbox"
                  checked={data.roomTasks.some((g) => g.channel === channel && g.task === task)}
                  onChange={(e) => act({ op: "roomGrant", channel, task, enabled: e.target.checked })}
                />
                T{task} · {data.tasks.find((t) => t.id === task)?.goal}
              </label>
            ))}
          </>
        )}
      </details>
    </div>
  );
}
