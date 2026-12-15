import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Modal } from "../components/Modal";
import { useStore } from "../lib/store";
import { errMsg } from "../lib/util";
import type { Board, Task } from "../lib/bot";
import type { RepoChanges } from "../lib/types";

type Action =
  | { kind: "fork"; source: string }
  | { kind: "attach" | "detach"; workspace: string }
  | { kind: "apply"; patch: string }
  | { kind: "test"; preset: string }
  | { kind: "commit"; message: string }
  | { kind: "push" };
type Preview = { token: string; title: string; detail: string };
export type ChangeProps = { data: Board; task: Task; refresh: () => Promise<void> };

export function BotChanges({ data, task, refresh, rows }: ChangeProps & { rows: RepoChanges[] }) {
  const [selected, select] = useState("");
  const [origin, setOrigin] = useState("");
  const [busy, setBusy] = useState("");
  const [receipt, setReceipt] = useState("");
  const [preview, setPreview] = useState<Preview>();
  const branches = data.branches.filter((b) => b.task === task.id);
  const current = branches.find((b) => b.path === selected) ?? branches[0];
  const sources = rows.filter((r) => !r.extra && !r.error);
  const source = sources.find((s) => s.path === origin)?.path ?? sources[0]?.path;
  const running = ["running", "waiting", "starting"].includes(task.state);
  const log = data.operations.filter((o) => o.task === task.id);
  async function review(action: Action) {
    setBusy("正在生成预览…");
    setReceipt("");
    try {
      setPreview(
        await invoke<Preview>("bot_preview", { task: task.id, path: action.kind === "fork" ? "" : current.path, action }),
      );
    } catch (e) {
      setReceipt(errMsg(e));
    } finally {
      setBusy("");
    }
  }
  async function execute(p: Preview) {
    setPreview(undefined);
    setBusy(p.title + "中…");
    try {
      const result = await invoke<string>("bot_execute", { token: p.token });
      setReceipt(result);
      if (p.title === "创建隔离工作树") select("");
    } catch (e) {
      setReceipt(errMsg(e));
    } finally {
      const store = useStore.getState();
      store.bumpGit();
      await Promise.all([refresh(), store.refresh(), store.loadWorktrees().catch(() => {})]);
      setBusy("");
    }
  }
  return (
    <section className="bot-workbench">
      <div className="bot-row">
        <b>隔离改动</b>
        <small>仅桌面审批</small>
      </div>
      {running ? (
        <p>本轮结束后，可从已提交版本创建独立工作树。</p>
      ) : (
        <>
          <p>从选定仓库的 HEAD 新建分支。每项操作都会先显示预览。</p>
          <fieldset disabled={!!busy || !!preview}>
            <div className="bot-actions">
              <select aria-label="源工作树" value={source ?? ""} onChange={(e) => setOrigin(e.target.value)}>
                {sources.map((r) => (
                  <option key={r.path} value={r.path}>
                    {r.name} · {r.branch || r.path}
                  </option>
                ))}
              </select>
              <button className="btn sm" disabled={!source} onClick={() => review({ kind: "fork", source })}>
                创建隔离工作树
              </button>
            </div>
            {current && (
              <>
                <div className="bot-actions">
                  <select aria-label="目标分支" value={current.path} onChange={(e) => select(e.target.value)}>
                    {branches.map((b) => (
                      <option key={b.id} value={b.path}>
                        {b.branch}
                      </option>
                    ))}
                  </select>
                  <small>{current.path}</small>
                </div>
                <Editor
                  key={current.path}
                  task={task.id}
                  path={current.path}
                  review={review}
                  setBusy={setBusy}
                  report={setReceipt}
                />
              </>
            )}
          </fieldset>
        </>
      )}
      {busy && <p role="status">{busy}</p>}
      {receipt && (
        <pre className="bot-output" role="status">
          {receipt}
        </pre>
      )}
      {log.length > 0 && (
        <details>
          <summary>操作记录 · {log.length}</summary>
          {log.map((o) => (
            <div key={o.id}>
              <small>
                {new Date(o.at).toLocaleString()} · {o.path}
              </small>
              <pre className="bot-output">{o.summary || o.kind + " · 执行中"}</pre>
            </div>
          ))}
        </details>
      )}
      {preview && (
        <Modal
          title={"确认" + preview.title}
          width="min(820px, 92vw)"
          onClose={() => setPreview(undefined)}
          footer={
            <>
              <button className="btn" onClick={() => setPreview(undefined)}>
                取消
              </button>
              <button className="btn primary" onClick={() => execute(preview)}>
                确认{preview.title}
              </button>
            </>
          }
        >
          <p>审批只可使用一次，5 分钟后失效。请核对目标路径与改动。</p>
          <pre className="bot-output bot-preview">{preview.detail}</pre>
        </Modal>
      )}
    </section>
  );
}

function Editor({
  task,
  path,
  review,
  setBusy,
  report,
}: {
  task: number;
  path: string;
  review: (a: Action) => Promise<void>;
  setBusy: (s: string) => void;
  report: (s: string) => void;
}) {
  const workspaces = useStore((s) => s.workspaces);
  const [ws, setWs] = useState("");
  const workspace = workspaces.find((w) => w.id === ws) ?? workspaces[0];
  const attached = workspace?.items.some((i) => i.path === path);
  const [instruction, setInstruction] = useState("");
  const [patch, setPatch] = useState("");
  const [message, setMessage] = useState("");
  const [preset, setPreset] = useState("node");
  async function draft() {
    report("");
    setBusy("正在只读分析并起草补丁…");
    try {
      setPatch(await invoke<string>("bot_draft", { task, path, instruction }));
    } catch (e) {
      report(errMsg(e));
    } finally {
      setBusy("");
    }
  }
  return (
    <>
      {workspace && (
        <div className="bot-actions">
          <select aria-label="目标工作区" value={workspace.id} onChange={(e) => setWs(e.target.value)}>
            {workspaces.map((w) => (
              <option key={w.id} value={w.id}>
                {w.name}
              </option>
            ))}
          </select>
          <button className="btn sm" onClick={() => review({ kind: attached ? "detach" : "attach", workspace: workspace.id })}>
            {attached ? "移出工作区" : "加入工作区"}
          </button>
        </div>
      )}
      <div className="bot-row">
        <input
          value={instruction}
          onChange={(e) => setInstruction(e.target.value)}
          maxLength={2000}
          placeholder="描述改动要求，或直接在下方粘贴补丁"
        />
        <button className="btn sm" disabled={!instruction.trim() || !!patch} onClick={draft}>
          起草补丁
        </button>
      </div>
      <textarea
        rows={6}
        spellCheck={false}
        value={patch}
        onChange={(e) => setPatch(e.target.value)}
        placeholder="可编辑的统一补丁，以 diff --git 开头"
      />
      <div className="bot-actions">
        <button
          className="btn sm primary"
          disabled={!patch.trim()}
          onClick={() => review({ kind: "apply", patch: patch.endsWith("\n") ? patch : patch + "\n" })}
        >
          预览补丁
        </button>
        <button className="btn sm ghost" disabled={!patch} onClick={() => setPatch("")}>
          清空草稿
        </button>
      </div>
      <div className="bot-actions">
        <select aria-label="测试预设" value={preset} onChange={(e) => setPreset(e.target.value)}>
          <option value="node">npm test</option>
          <option value="rust">cargo test --locked</option>
          <option value="python">Python unittest</option>
          <option value="go">go test ./...</option>
        </select>
        <button className="btn sm" onClick={() => review({ kind: "test", preset })}>
          运行测试
        </button>
      </div>
      <div className="bot-row">
        <input value={message} onChange={(e) => setMessage(e.target.value)} maxLength={500} placeholder="本地提交信息" />
        <button className="btn sm" disabled={!message.trim()} onClick={() => review({ kind: "commit", message })}>
          预览提交
        </button>
        <button className="btn sm" onClick={() => review({ kind: "push" })}>
          预览推送
        </button>
      </div>
    </>
  );
}
