import { useState } from "react";
import type { Board, BotCommand } from "../lib/bot";
import type { Scope } from "../lib/types";

type Controls = { data: Board; act: (cmd: BotCommand) => Promise<void> };
export function Knowledge({ data, act, label, open }: { label: (s: Scope) => string; open: (sid: string) => void } & Controls) {
  const [query, setQuery] = useState("");
  const status = { expired: "已过期", pending: "待确认", active: "生效中", superseded: "已被替代" };
  return (
    <>
      <h3>项目知识</h3>
      <p>
        在仓库或工作区任务的交接记录中另起一行写「架构：…」「约定：…」或「测试：…」。保存后在此审核。确认会替代同项目同名旧版本，手动项目偏好优先。
      </p>
      <p>已确认的知识保留 90 天有效期，到期后停止引用。搜索范围含历史版本。</p>
      <input aria-label="搜索项目知识" placeholder="搜索项目、内容或状态" value={query} onChange={e => setQuery(e.target.value)} />
      {data.knowledge.filter(k => [k.name, k.value, status[k.state], label(JSON.parse(k.scope))].join(" ").toLowerCase().includes(query.trim().toLowerCase())).map((k) => (
        <section key={k.id}>
          <div className="bot-row">
            <b>{k.name}</b>
            <small>
              {status[k.state]} · {label(JSON.parse(k.scope))}
            </small>
          </div>
          {k.previous && <small>将替代原值 · {k.previous}</small>}
          <p>{k.value}</p>
          <div className="bot-actions">
            <button className="btn sm ghost" onClick={() => open(k.sid)}>
              来源 T{k.task} · {new Date(k.at).toLocaleDateString()}
            </button>
            {(k.state === "pending" || k.state === "expired") && (
              <button className="btn sm primary" onClick={() => act({ op: "knowledge", id: k.id, accept: true })}>
                {k.state === "expired" ? "重新确认 90 天" : k.previous ? "确认替代" : "确认采用"}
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
    </div>
  );
}
