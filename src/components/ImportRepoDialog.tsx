import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import { errMsg, uid } from "../lib/util";
import { confirmOk } from "./Dialogs";
import { Modal } from "./Modal";

export function ImportRepoDialog({ onClose }: { onClose: () => void }) {
  const [tab, setTab] = useState<"local" | "url">("local");
  const [path, setPath] = useState("");
  const [url, setUrl] = useState("");
  const [parent, setParent] = useState("");
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState("");
  const [error, setError] = useState("");
  const refresh = useStore((s) => s.refresh);
  const select = useStore((s) => s.select);
  const toast = useStore((s) => s.toast);
  const settings = useStore((s) => s.settings);

  useEffect(() => setParent(settings?.cloneRoot ?? ""), [settings]);

  const pick = async (set: (p: string) => void) => {
    const p = await open({ directory: true, multiple: false });
    if (typeof p === "string") set(p);
  };

  const done = async (id: string, msg: string) => {
    await refresh();
    select({ kind: "repo", id });
    toast(msg, "success");
    onClose();
  };

  const addLocal = async () => {
    setBusy(true);
    setError("");
    try {
      const r = await api.repoAddLocal(path);
      await done(r.id, `已导入 ${r.name}`);
    } catch (e) {
      const m = errMsg(e);
      if (m.startsWith("NOT_A_REPO") && (await confirmOk({ title: "不是 Git 仓库", message: "该目录还不是 Git 仓库，是否执行 git init 并导入？", okText: "初始化并导入" }))) {
        try {
          const r = await api.repoAddLocal(path, true);
          await done(r.id, `已初始化并导入 ${r.name}`);
        } catch (e2) {
          setError(errMsg(e2));
        }
      } else {
        setError(m.replace(/^NOT_A_REPO: /, ""));
      }
    } finally {
      setBusy(false);
    }
  };

  const clone = async () => {
    setBusy(true);
    setError("");
    const task = uid();
    const un = await listen<{ taskId: string; line: string }>("clone-progress", (e) => {
      if (e.payload.taskId === task) setProgress(e.payload.line);
    });
    try {
      const r = await api.repoClone(task, url, parent, name);
      await done(r.id, `已克隆 ${r.name}`);
    } catch (e) {
      setError(errMsg(e));
    } finally {
      un();
      setBusy(false);
    }
  };

  return (
    <Modal
      title="导入仓库"
      onClose={() => !busy && onClose()}
      footer={
        <>
          <button className="btn" disabled={busy} onClick={onClose}>取消</button>
          {tab === "local" ? (
            <button className="btn primary" disabled={busy || !path.trim()} onClick={addLocal}>导入</button>
          ) : (
            <button className="btn primary" disabled={busy || !url.trim()} onClick={clone}>{busy ? "克隆中…" : "克隆"}</button>
          )}
        </>
      }
    >
      <div className="seg-tabs">
        <button className={tab === "local" ? "on" : ""} onClick={() => setTab("local")}>本地目录</button>
        <button className={tab === "url" ? "on" : ""} onClick={() => setTab("url")}>Git 链接</button>
      </div>
      {tab === "local" ? (
        <div className="field">
          <div className="field-label">仓库目录</div>
          <div className="row">
            <input className="input" value={path} placeholder="/path/to/repo" onChange={(e) => setPath(e.target.value)} />
            <button className="btn" onClick={() => pick(setPath)}>浏览…</button>
          </div>
        </div>
      ) : (
        <>
          <div className="field">
            <div className="field-label">Git 链接</div>
            <input className="input" autoFocus value={url} placeholder="https://github.com/org/repo.git 或 git@github.com:org/repo.git" onChange={(e) => setUrl(e.target.value)} />
          </div>
          <div className="field">
            <div className="field-label">克隆到</div>
            <div className="row">
              <input className="input" value={parent} onChange={(e) => setParent(e.target.value)} />
              <button className="btn" onClick={() => pick(setParent)}>浏览…</button>
            </div>
          </div>
          <div className="field">
            <div className="field-label">文件夹名（可选）</div>
            <input className="input" value={name} placeholder="默认取仓库名" onChange={(e) => setName(e.target.value)} />
          </div>
          {busy && <div className="progress-line mono">{progress || "连接中…"}</div>}
        </>
      )}
      {error && <div className="error-box">{error}</div>}
    </Modal>
  );
}
