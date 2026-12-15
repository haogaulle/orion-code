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
  const direct = data.channels.some((c) => c.id === channel && c.approved);
  const supported = data.groupControl.includes(channel);
  const [tenant, setTenant] = useState("");
  const [chat, setChat] = useState("");
  const [sender, setSender] = useState("");
  const control = !!room?.expected;
  const identity = room?.peer || room?.expected;
  const [route, operator] = identity ? JSON.parse(identity) : [];
  const tasks = data.tasks.filter((t) => t.managed && (control || data.grants.some((g) => g.channel === channel && g.task === t.id)));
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
      <details open={!!room || supported}>
        <summary>{control ? "专用群指令" : "群聊授权"} · {room?.confirmed ? "已绑定" : valid ? "待确认" : "未绑定"}</summary>
        {!room && (
          <>
            <p>专用群可点名机器人申请新建或续接只读任务，每次都需桌面确认。群内只显示编号和状态，无需私聊配对。</p>
            {supported ? (
              <div className="bot-group-setup">
                <label>机器人身份<input placeholder="tenantId，例如 tt:123" maxLength={256} value={tenant} onChange={(e) => setTenant(e.target.value)} /></label>
                <label>群 ID<input placeholder="chatId" maxLength={256} value={chat} onChange={(e) => setChat(e.target.value)} /></label>
                <label>操作者 ID<input placeholder="senderId" maxLength={256} value={sender} onChange={(e) => setSender(e.target.value)} /></label>
                <button className="btn sm primary" disabled={!tenant.trim() || !chat.trim() || !sender.trim()}
                  onClick={() => act({ op: "controlCode", channel, tenant, chat, sender })}>生成专用群配对码</button>
              </div>
            ) : (
              <small>{data.status[channel] === "已连接" ? "插件未协商群指令能力。" : "连接支持群指令的插件后可设置专用群。"}</small>
            )}
          </>
        )}
        {route && (
          <p>{room?.peer ? "收到的身份" : "指定身份"} · 机器人 {route.tenantId} · 群 {route.chatId} · 操作者 {operator}</p>
        )}
        {control && !supported && <p>当前连接未协商群指令，已暂停该群收发。</p>}
        {room?.code && valid && (
          <p>请在 5 分钟内用{control ? "指定" : "已配对"}账号在目标群点名机器人，发送 <code>/oc group {room.code}</code>，再回桌面核对身份。</p>
        )}
        {room && !room.confirmed && !valid && <p>配对已过期，请移除后重新生成。</p>}
        <div className="bot-actions">
          {direct && !room && (
            <button className="btn sm" onClick={() => act({ op: "roomCode", channel })}>
              用已配对私聊绑定查询群
            </button>
          )}
          {!!room?.peer && !room.confirmed && valid && (
            <button className="btn sm primary" onClick={() => act({ op: "roomConfirm", channel, peer: room.peer! })}>
              确认此群和操作者
            </button>
          )}
          {room && (
            <button className="btn sm ghost" onClick={() => act({ op: "roomRemove", channel })}>
              {room.confirmed ? "撤销群授权" : "取消配对"}
            </button>
          )}
        </div>
        {!!room?.confirmed && (
          <>
            <p>{control
              ? "点名机器人发送 /oc new 需求 或 /oc ask T1 补充要求。勾选的任务可查询、接收进度和申请续接。"
              : "群内只公开勾选任务的编号与状态。请先在任务详情中授权此私聊。"}
              可用 /oc inbox 或 /oc status T1 查询。
            </p>
            {tasks.map(({ id: task, goal }) => (
              <label className="check" key={task}>
                <input
                  type="checkbox"
                  checked={data.roomTasks.some((g) => g.channel === channel && g.task === task)}
                  onChange={(e) => act({ op: "roomGrant", channel, task, enabled: e.target.checked })}
                />
                T{task} · {goal}
              </label>
            ))}
          </>
        )}
      </details>
    </div>
  );
}
