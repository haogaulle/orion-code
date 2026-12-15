import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import { bot, type Board, type BotCommand, type Task } from "../lib/bot";
import { useStore, run } from "../lib/store";
import { errMsg } from "../lib/util";
import type { SessionMeta, Scope, RepoChanges } from "../lib/types";
import { confirmDialog, promptDialog } from "../components/Dialogs";
import { BotChanges, type ChangeProps } from "./BotChanges";
import { ChannelControls, Knowledge } from "./BotControls";
import { CreateWorkspaceDialog } from "../components/CreateWorkspaceDialog";
import "../styles/bot.css";

const states: Record<string, string> = {
  waiting: "等你回答",
  interrupted: "已中断",
  review: "待核对",
  failed: "执行失败",
  stopped: "已停止",
  done: "本轮结束",
  running: "执行中",
  starting: "启动中",
};
const when = (t: number) =>
  new Date(t).toLocaleString([], { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
const groups = [
  ["待我处理", ["waiting", "failed", "interrupted", "review"]],
  ["进行中", ["starting", "running"]],
  ["最近结束", ["done", "stopped"]],
] as const;

function jump(session: SessionMeta) {
  const { scope } = session;
  const key = { repo: "repo", workspace: "ws", worktree: "wt" }[scope.kind] + "." + scope.id;
  try {
    localStorage.setItem("tab." + key, "sessions");
    const prev = localStorage.getItem("side." + key);
    if (prev) localStorage.setItem("side." + key, JSON.stringify({ ...JSON.parse(prev), max: false }));
  } catch {
    /* navigation still works with storage disabled */
  }
  const s = useStore.getState();
  s.setActiveSession(scope, session.id);
  s.select(scope);
}

function Changes({ session, ...props }: { session: SessionMeta } & ChangeProps) {
  const [rows, setRows] = useState<RepoChanges[]>();
  const [error, setError] = useState("");
  const [tick, setTick] = useState(0);
  useEffect(() => {
    let alive = true;
    setError("");
    setRows(undefined);
    api
      .scopeChanges(session.scope, session.id)
      .then((x) => {
        if (alive) setRows(x);
      })
      .catch((e) => {
        if (alive) setError(errMsg(e));
      });
    return () => {
      alive = false;
    };
  }, [session.id, session.status, tick]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <>
      <section>
        <div className="bot-row">
          <b>当前工作目录</b>
          <button className="btn ghost sm" onClick={() => setTick((t) => t + 1)}>
            刷新 Git
          </button>
        </div>
        {error || (!rows && "正在读取…")}
        {rows?.map((r) => (
          <div key={r.path} className="bot-row" title={r.path}>
            <span>
              {r.name} · {r.branch || "游离 HEAD"} {r.extra && " · 附加"}
            </span>
            <span>{r.error || (r.files.length ? r.files.length + " 处改动" : "干净")}</span>
          </div>
        ))}
      </section>
      <BotChanges {...props} rows={rows ?? []} />
    </>
  );
}

function peerLabel(peer?: string) {
  if (!peer) return "未绑定";
  const [r, id] = JSON.parse(peer);
  return `租户 ${r.tenantId} · 账号 ${id} · 私聊 ${r.chatId}`;
}

export function BotView() {
  const [creating, setCreating] = useState<boolean | { id: number; prompt: string }>(false);
  const [data, setData] = useState<Board>();
  const [error, setError] = useState("");
  const seq = useRef(0);
  const [tab, setTab] = useState("任务");
  const [selected, pick] = useState<number>();
  const [target, setTarget] = useState("");
  const [agent, setAgent] = useState<string>(useStore.getState().settings?.defaultAgent || "codex");
  const [goal, setGoal] = useState("");
  const [filter, setFilter] = useState("");
  const [busy, setBusy] = useState(false);
  const [exe, setExe] = useState("");
  const [script, setScript] = useState("");
  const [key, setKey] = useState("");
  const [value, setValue] = useState("");
  const [project, setProject] = useState("");
  const sessions = useStore((s) => s.sessions);
  const repos = useStore((s) => s.repos);
  const workspaces = useStore((s) => s.workspaces);
  const worktrees = useStore((s) => s.worktrees);
  const refresh = useCallback(async () => {
    const n = ++seq.current;
    try {
      const next = await bot<Board>({ op: "snapshot" });
      if (n === seq.current) {
        setData(next);
        setError("");
      }
    } catch (e) {
      if (n === seq.current) setError(errMsg(e));
    }
  }, []);
  useEffect(() => {
    void refresh();
    const timer = setInterval(() => {
      if (!document.hidden) void refresh();
    }, 2500);
    return () => {
      clearInterval(timer);
      seq.current++;
    };
  }, [refresh]);
  async function act(cmd: BotCommand, ok?: () => void) {
    if (busy) return;
    setBusy(true);
    try {
      const sid = await bot<string | null>(cmd);
      if (sid) {
        const board = await bot<Board>({ op: "snapshot" });
        pick(board.tasks.find((t) => t.sid === sid)?.id);
      }
      ok?.();
    } catch (e) {
      useStore.getState().toast(errMsg(e), "error");
    } finally {
      await refresh();
      setBusy(false);
    }
  }

  const options = [
    ...workspaces.map((w) => ({ name: "工作区 · " + w.name, id: JSON.stringify({ kind: "workspace", id: w.id }) })),
    ...repos.map((r) => ({ name: "仓库 · " + r.name, id: JSON.stringify({ kind: "repo", id: r.id }) })),
    ...Object.values(worktrees)
      .flat()
      .filter((w) => w.exists && !w.isRepoRoot)
      .map((w) => ({ name: "工作树 · " + w.path, id: JSON.stringify({ kind: "worktree", id: w.path }) })),
  ];
  const scopeOptions = options.map((o) => (
    <option key={o.id} value={o.id}>
      {o.name}
    </option>
  ));
  const label = (s: Scope) => options.find((o) => o.id === JSON.stringify(s))?.name ?? s.id;
  const find = (sid: string) => sessions.find((s) => s.id === sid);
  const task = data?.tasks.find((t) => t.id === selected) ?? data?.tasks[0];
  const current = task && find(task.sid);
  const visible = (t: Task) =>
    ("T" + t.id + " " + t.goal + " " + t.note + " " + (find(t.sid) ? label(find(t.sid)!.scope) : ""))
      .toLowerCase()
      .includes(filter.trim().toLowerCase());
  const pending = data?.requests.length ?? 0;
  return (
    <div className="bot-page">
      <header>
        <h2>主 Bot</h2>
        {["任务", "记忆", "IM 接入"].map((name) => (
          <button key={name} className={tab === name ? "on" : ""} onClick={() => setTab(name)}>
            {name}
            {name === "任务" && pending > 0 && " · " + pending}
          </button>
        ))}
        <div className="grow" />
        <button onClick={() => setCreating(true)}>新建工作区</button>
        <button onClick={refresh}>刷新</button>
      </header>
      {creating && (
        <CreateWorkspaceDialog
          request={typeof creating === "object" ? creating : undefined}
          onClose={() => {
            setCreating(false);
            void refresh();
          }}
        />
      )}
      {error && <p className="bot-error">{error}</p>}
      {data && tab === "任务" && (
        <>
          <form
            className="bot-start"
            onSubmit={(e) => {
              e.preventDefault();
              if (target && goal.trim())
                void act({ op: "start", scope: JSON.parse(target), agent, goal }, () => {
                  setGoal("");
                  setFilter("");
                });
            }}
          >
            <textarea
              aria-label="任务目标"
              maxLength={1500}
              rows={2}
              value={goal}
              onChange={(e) => setGoal(e.target.value)}
              placeholder="让主 Bot 分派只读任务，例如「梳理当前分支的改动，列出仍需验证的部分」"
            />
            <div className="bot-row">
              <select required aria-label="工作范围" value={target} onChange={(e) => setTarget(e.target.value)}>
                <option value="">选择工作范围</option>
                {scopeOptions}
              </select>
              <select aria-label="执行 Agent" value={agent} onChange={(e) => setAgent(e.target.value)}>
                <option value="codex">Codex</option>
                <option value="claude">Claude Code</option>
                <option value="antigravity">Antigravity</option>
              </select>
              <div className="grow" />
              <button disabled={busy || !goal.trim() || !target} className="btn primary">
                启动只读任务
              </button>
            </div>
          </form>
          <div className="bot-columns">
            <aside>
              <input
                type="search"
                placeholder="搜索编号、项目或交接记录"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
              />
              {data.requests.some((r) => r.task !== null) && <h4>手机续接请求</h4>}
              {data.requests
                .filter((r) => r.task !== null)
                .map((r) => (
                  <button key={r.id} className="bot-card" onClick={() => pick(r.task ?? undefined)}>
                    T{r.task} · {r.prompt.slice(0, 48)}
                  </button>
                ))}
              {groups.map(([name, keys]) => {
                const rows = data.tasks.filter((t) => keys.some((k) => k === t.state) && visible(t));
                return rows.length ? (
                  <div key={name}>
                    <h4>
                      {name} · {rows.length}
                    </h4>
                    {rows.map((t) => (
                      <button key={t.id} className={"bot-card " + (t.id === task?.id ? "active" : "")} onClick={() => pick(t.id)}>
                        <span className="bot-row">
                          <b>T{t.id}</b>
                          <span className={"state " + t.state}>{states[t.state]}</span>
                        </span>
                        <span className="bot-title">{t.goal}</span>
                        <small>{when(t.updated)}</small>
                      </button>
                    ))}
                  </div>
                ) : null;
              })}
              {!data.tasks.some(visible) && <p>暂无匹配任务</p>}
            </aside>
            <article>
              {data.requests
                .filter((r) => r.workspace)
                .map((r) => (
                  <section key={r.id} className="bot-request">
                    <b>新建工作区 · {peerLabel(data.channels.find((c) => c.id === r.channel)?.peer)}</b>
                    <p>{r.prompt}</p>
                    {r.workspace === "review" && <p>上次操作未确认成功。请核对工作区和分支，不会自动重试。</p>}
                    <div className="bot-actions">
                      {r.workspace === "pending" && (
                        <button className="btn primary" onClick={() => setCreating(r)}>
                          选择成员与分支
                        </button>
                      )}
                      {r.workspace === "running" ? (
                        <span>正在创建…</span>
                      ) : (
                        <button className="btn" onClick={() => act({ op: "reject", id: r.id })}>
                          {r.workspace === "review" ? "核对后关闭" : "拒绝"}
                        </button>
                      )}
                    </div>
                  </section>
                ))}
              {data.requests
                .filter((r) => r.task === null && !r.workspace)
                .map((r) => (
                  <section key={r.id} className="bot-request">
                    <b>新任务 · {peerLabel(data.channels.find((c) => c.id === r.channel)?.peer)}</b>
                    <p>{r.prompt}</p>
                    <p>确认后在上方选择的范围内启动新的只读任务，并向请求人开放目标、状态、单选回答、停止与续接请求。</p>
                    <div className="bot-actions">
                      <button
                        className="btn primary"
                        disabled={!target || busy}
                        onClick={() => act({ op: "assign", scope: JSON.parse(target), agent, id: r.id })}
                      >
                        {target ? "确认并分派给 " + agent : "请先在上方选择范围"}
                      </button>
                      <button className="btn" onClick={() => act({ op: "reject", id: r.id })}>
                        拒绝
                      </button>
                    </div>
                  </section>
                ))}
              {!task ? (
                <section>
                  <h3>从已有会话开始</h3>
                  <p>打开任意会话，点击「交给主 Bot」即可跟进。也可以在上方选择工作范围，分派新的只读任务。</p>
                  {sessions
                    .slice()
                    .sort((a, b) => b.updatedAt - a.updatedAt)
                    .slice(0, 6)
                    .map((m) => (
                      <div key={m.id} className="bot-row">
                        <span>{m.title}</span>
                        <button className="btn sm" onClick={() => act({ op: "follow", sid: m.id })}>
                          跟进
                        </button>
                      </div>
                    ))}
                </section>
              ) : (
                <>
                  <section>
                    <div className="bot-row">
                      <b>
                        T{task.id} · {states[task.state]}
                      </b>
                      <small>
                        {current && label(current.scope)} · {current?.agent}
                      </small>
                    </div>
                    <h3>{task.goal}</h3>
                    <div className="bot-actions">
                      {current && (
                        <button className="btn" onClick={() => jump(current)}>
                          打开会话
                        </button>
                      )}
                      {current?.status === "running" && (
                        <button className="btn" onClick={() => run(() => api.sessionStop(task.sid))}>
                          停止本轮
                        </button>
                      )}
                      <button
                        className="btn ghost"
                        onClick={async () => {
                          if (
                            (
                              await confirmDialog({
                                title: "停止跟进 T" + task.id + "？",
                                message: "删除任务、交接记录、授权与通知。原会话及运行中的进程会保留。",
                              })
                            ).ok
                          )
                            void act({ op: "forgetTask", id: task.id });
                        }}
                      >
                        停止跟进
                      </button>
                    </div>
                  </section>
                  {data.requests
                    .filter((r) => r.task === task.id)
                    .map((r) => (
                      <section key={r.id} className="bot-request">
                        <b>待确认 · {peerLabel(data.channels.find((c) => c.id === r.channel)?.peer)}</b>
                        <p>{r.prompt}</p>
                        <p>将创建新的只读会话，带入任务目标、交接记录和适用偏好。请检查请求内容和上方工作范围。</p>
                        <div className="bot-actions">
                          <button
                            className="btn primary"
                            disabled={busy || current?.status === "running"}
                            onClick={() => act({ op: "accept", id: r.id })}
                          >
                            确认并执行
                          </button>
                          <button className="btn" onClick={() => act({ op: "reject", id: r.id })}>
                            拒绝
                          </button>
                        </div>
                      </section>
                    ))}
                  <section>
                    <div className="bot-row">
                      <b>交接记录</b>
                      <button
                        className="btn sm ghost"
                        onClick={async () => {
                          const text = await promptDialog({
                            title: "T" + task.id + " · 交接记录",
                            multiline: true,
                            allowEmpty: true,
                            initial: task.note,
                            placeholder: "已完成、待验证、下一步",
                          });
                          if (text !== null) void act({ op: "note", id: task.id, text });
                        }}
                      >
                        编辑
                      </button>
                    </div>
                    <p>
                      {task.note || "可在这里记下结论和下一步。以「约定：」或「架构：」开头的行会在记忆页生成待审核的项目知识。"}
                    </p>
                    <div className="bot-actions">
                      {current && (
                        <button
                          className="btn sm"
                          disabled={busy}
                          onClick={() =>
                            run(async () => {
                              const items = (await api.sessionDetail(current.id)).items;
                              const answer = items.reverse().find((i) => i.kind === "assistant" && i.text)?.text;
                              if (!answer) throw new Error("此会话还没有可摘录的回复");
                              const text = await promptDialog({
                                title: "确认摘录到交接记录",
                                label: "仅保留必要的结论，后续主 Bot 续接时会使用这段内容。",
                                initial: answer.slice(0, 2000),
                                multiline: true,
                              });
                              if (text) await act({ op: "note", id: task.id, text });
                            })
                          }
                        >
                          摘录最近回复
                        </button>
                      )}
                      {task.note &&
                        data.channels
                          .filter((c) => data.grants.some((g) => g.task === task.id && g.channel === c.id))
                          .map((c) => (
                            <button
                              key={c.id}
                              className="btn sm"
                              disabled={busy}
                              onClick={async () => {
                                if (
                                  (
                                    await confirmDialog({
                                      title: "将下列交接记录发送到私聊？",
                                      message: peerLabel(c.peer) + "\n\n" + task.note,
                                      okText: "确认发送",
                                    })
                                  ).ok
                                )
                                  await act({ op: "share", channel: c.id, task: task.id, text: task.note }, () =>
                                    useStore.getState().toast("已加入投递队列"),
                                  );
                              }}
                            >
                              发送给 {peerLabel(c.peer)}
                            </button>
                          ))}
                    </div>
                  </section>
                  {current && <Changes key={current.id} session={current} data={data} task={task} refresh={refresh} />}
                  <section>
                    <b>执行记录</b>
                    {data.history
                      .filter((h) => h.task === task.id)
                      .map((h) => (
                        <div className="bot-row" key={h.turn}>
                          <span>
                            {when(h.at)} · {states[h.state]}
                          </span>
                          <button className="btn sm ghost" disabled={!find(h.sid)} onClick={() => jump(find(h.sid)!)}>
                            查看会话
                          </button>
                        </div>
                      ))}
                  </section>
                  <section>
                    <b>私聊授权</b>
                    <p>
                      {!task.managed
                        ? "此会话仅在桌面跟进。请从主 Bot 新建只读任务以启用 IM。"
                        : "授权后可见目标、状态、普通单选问题，可回答、停止本轮或请求续接。原文与代码留在桌面。手动续聊会撤销共享。"}
                    </p>
                    {!!task.managed &&
                      data.channels
                        .filter((c) => c.approved)
                        .map((c) => (
                          <label className="check" key={c.id}>
                            <input
                              type="checkbox"
                              checked={data.grants.some((g) => g.channel === c.id && g.task === task.id)}
                              onChange={(e) => act({ op: "grant", channel: c.id, task: task.id, enabled: e.target.checked })}
                            />
                            {peerLabel(c.peer)}
                          </label>
                        ))}
                    <button className="btn sm" onClick={() => setTab("IM 接入")}>
                      管理接入
                    </button>
                  </section>
                </>
              )}
            </article>
          </div>
        </>
      )}
      {data && tab === "记忆" && (
        <article className="bot-settings">
          <Knowledge
            data={data}
            act={act}
            label={label}
            open={(sid) => {
              const s = find(sid);
              if (s) jump(s);
            }}
          />
          <h3>明确保存的偏好</h3>
          <p>用于主 Bot 新会话和补丁草稿。同名项目偏好优先。删除会停止后续注入，原会话仍保留历史。请勿填写密钥。</p>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void act({ op: "remember", scope: project ? JSON.parse(project) : null, name: key, value }, () => {
                setKey("");
                setValue("");
              });
            }}
          >
            <div className="bot-row">
              <select aria-label="记忆范围" value={project} onChange={(e) => setProject(e.target.value)}>
                <option value="">个人通用</option>
                {scopeOptions.filter((o) => JSON.parse(o.props.value).kind !== "worktree")}
              </select>
              <input
                maxLength={60}
                placeholder="偏好名，例如「回复语言」"
                required
                value={key}
                onChange={(e) => setKey(e.target.value)}
              />
            </div>
            <textarea
              maxLength={400}
              required
              rows={3}
              placeholder="具体偏好"
              value={value}
              onChange={(e) => setValue(e.target.value)}
            />
            <button className="btn primary" disabled={busy}>
              保存或更新
            </button>
          </form>
          {data.memory.map((m) => (
            <section key={m.id}>
              <div className="bot-row">
                <b>{m.name}</b>
                <small>
                  {m.scope ? label(JSON.parse(m.scope)) : "个人通用"} · {when(m.updated)}
                </small>
              </div>
              <p>{m.value}</p>
              <div className="bot-actions">
                <button
                  className="btn sm"
                  onClick={() => {
                    setKey(m.name);
                    setValue(m.value);
                    setProject(m.scope);
                  }}
                >
                  载入编辑
                </button>
                <button className="btn sm ghost" onClick={() => act({ op: "forget", id: m.id })}>
                  遗忘
                </button>
              </div>
            </section>
          ))}
        </article>
      )}
      {data && tab === "IM 接入" && (
        <article className="bot-settings">
          <h3>本机插件 · OC IM v1</h3>
          <label className="check">
            <input
              type="checkbox"
              disabled={!data.tray && !data.background}
              checked={data.background}
              onChange={(e) => act({ op: "background", enabled: e.target.checked })}
            />
            关闭主窗口后继续运行
          </label>
          <small>{data.tray ? "从托盘恢复或退出。Linux 下关闭时最小化，关闭此选项后可退出。" : "当前环境不支持后台运行。"}</small>
          <p>
            仅连接可信程序。插件以你的系统账号运行。可直接指定可执行文件，或填写 Python
            解释器与插件脚本的绝对路径。可在配对后启用自动连接。Slack 请用 oc 代替 /oc。
          </p>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void act({ op: "install", exe: exe.trim(), script: script.trim() }, () => {
                setExe("");
                setScript("");
              });
            }}
          >
            <input
              required
              value={exe}
              onChange={(e) => setExe(e.target.value)}
              placeholder="可执行文件或 Python 解释器绝对路径"
            />
            <input
              value={script}
              onChange={(e) => setScript(e.target.value)}
              placeholder="可选 · telegram.py、slack_adapter.py 或 mock.py 绝对路径"
            />
            <button className="btn primary" disabled={busy}>
              添加插件
            </button>
          </form>
          {data.channels.map((c) => {
            const status = data.status[c.id] || "未连接";
            const active = ["已连接", "正在连接"].includes(status);
            const valid = (c.expires ?? 0) > Date.now();
            return (
              <section key={c.id}>
                <div className="bot-row">
                  <b>{c.script || c.exe}</b>
                  <span>{status}</span>
                </div>
                <p>
                  实例 <code>{c.id}</code>
                </p>
                <p>
                  {peerLabel(c.peer)} · {c.approved ? "已确认" : valid ? "等待配对确认" : "未授权"}
                </p>
                {valid && c.code && (
                  <p>
                    请在 5 分钟内向机器人私聊发送 <code>/oc pair {c.code}</code>
                  </p>
                )}
                {c.uncertain > 0 && (
                  <p className="bot-error">{c.uncertain} 条消息投递待核实。请检查 IM，系统不会自动重复发送。</p>
                )}
                <div className="bot-actions">
                  <button className="btn" onClick={() => act({ op: active ? "disconnect" : "connect", channel: c.id })}>
                    {active ? "断开" : "连接"}
                  </button>
                  {!c.approved && (
                    <button className="btn" onClick={() => act({ op: "pair", channel: c.id })}>
                      生成配对码
                    </button>
                  )}
                  {!c.approved && c.peer && valid && (
                    <button className="btn primary" onClick={() => act({ op: "confirm", channel: c.id, peer: c.peer! })}>
                      确认此账号
                    </button>
                  )}
                  <button
                    className="btn ghost"
                    onClick={async () => {
                      if ((await confirmDialog({ title: "移除插件并撤销全部关联授权？", message: peerLabel(c.peer) })).ok)
                        void act({ op: "remove", channel: c.id });
                    }}
                  >
                    解绑并移除
                  </button>
                </div>
                {!!c.approved && <ChannelControls data={data} act={act} channel={c.id} />}
              </section>
            );
          })}
        </article>
      )}
    </div>
  );
}
