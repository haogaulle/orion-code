// Every open terminal, across all repositories, workspaces and worktrees, so
// terminals left running somewhere out of sight are easy to find and close.

import { findWorktree, useStore } from "../lib/store";
import type { Scope } from "../lib/types";
import { baseName } from "../lib/util";
import { paneLive, scopePanes, useTerms, type PaneMeta } from "../lib/terminal";
import { confirmOk } from "./Dialogs";
import { Icon } from "./Icon";
import { Modal } from "./Modal";

/** The scope a terminal key ("repo:<id>", "worktree:<path>"…) stands for. */
export function scopeOfKey(key: string): Scope | null {
  const i = key.indexOf(":");
  const kind = key.slice(0, i);
  const id = key.slice(i + 1);
  return kind === "repo" || kind === "workspace" || kind === "worktree" ? { kind, id } : null;
}

/** Name and icon of a scope, for listing it. */
export function useScopeName(): (key: string) => { name: string; sub: string; icon: string } {
  const { repos, workspaces, worktrees } = useStore();
  return (key) => {
    const s = scopeOfKey(key);
    if (s?.kind === "repo") return { name: repos.find((r) => r.id === s.id)?.name ?? "仓库", sub: "仓库", icon: "repo" };
    if (s?.kind === "workspace") return { name: workspaces.find((w) => w.id === s.id)?.name ?? "工作区", sub: "工作区", icon: "workspace" };
    if (s?.kind === "worktree") {
      const wt = findWorktree(worktrees, s.id);
      const repo = wt && repos.find((r) => r.id === wt.repoId);
      return { name: wt?.entry.branch ?? baseName(s.id), sub: repo ? `工作树 · ${repo.name}` : "工作树", icon: "branch" };
    }
    return { name: key, sub: "", icon: "terminal" };
  };
}

function status(m: PaneMeta): { text: string; cls: string } {
  if (m.run) {
    if (m.runState === "stopping") return { text: "正在停止", cls: "warn" };
    if (m.runState === "done") return { text: "已结束", cls: "" };
    return { text: "运行中", cls: "ok" };
  }
  return m.exited ? { text: "已退出", cls: "" } : { text: "Shell", cls: "ok" };
}

/** Open a pane where it lives: select its scope and show its terminal there. */
export function goToPane(paneId: string) {
  const m = useTerms.getState().meta[paneId];
  const scope = m && scopeOfKey(m.scope);
  if (!scope) return;
  useStore.getState().select(scope);
  useTerms.getState().showPane(paneId);
}

/** Close terminals, asking first when commands are still running in them. */
async function closeAll(keys: string[], what: string) {
  const st = useTerms.getState();
  const running = Object.values(st.meta).filter((m) => keys.includes(m.scope) && m.run && m.runState !== "done").length;
  if (running > 0) {
    const ok = await confirmOk({
      title: `关闭${what}`,
      message: `其中 ${running} 个终端仍在运行项目命令，关闭会结束这些命令。`,
      danger: true,
      okText: "全部关闭",
    });
    if (!ok) return;
  }
  for (const k of keys) useTerms.getState().closeScope(k);
}

export function TerminalsDialog({ onClose }: { onClose: () => void }) {
  const scopes = useTerms((s) => s.scopes);
  const meta = useTerms((s) => s.meta);
  const selection = useStore((s) => s.selection);
  const nameOf = useScopeName();
  const st = useTerms.getState();

  const groups = Object.keys(scopes)
    .map((key) => ({ key, panes: scopePanes(scopes[key]).filter((p) => meta[p.pane]) }))
    .filter((g) => g.panes.length > 0)
    .map((g) => ({ ...g, ...nameOf(g.key) }))
    .sort((a, b) => a.name.localeCompare(b.name));
  const total = groups.reduce((n, g) => n + g.panes.length, 0);
  const current = selection ? `${selection.kind}:${selection.id}` : "";

  const go = (paneId: string) => {
    goToPane(paneId);
    onClose();
  };

  return (
    <Modal
      title={`打开的终端${total ? `（${total}）` : ""}`}
      onClose={onClose}
      width={640}
      footer={
        <>
          <span className="grow muted small">双击一行可前往该终端</span>
          {total > 0 && (
            <button className="btn sm" onClick={() => closeAll(groups.map((g) => g.key), "所有终端")}>
              <Icon name="trash" size={13} /> 全部关闭
            </button>
          )}
          <button className="btn sm" onClick={onClose}>完成</button>
        </>
      }
    >
      {groups.length === 0 ? (
        <div className="empty">没有打开的终端</div>
      ) : (
        <div className="terms-list">
          {groups.map((g) => (
            <div key={g.key} className="terms-group">
              <div className="terms-group-head">
                <Icon name={g.icon} size={14} />
                <span className="ellipsis terms-group-name">{g.name}</span>
                <span className="muted small ellipsis">{g.sub}</span>
                {g.key === current && <span className="badge">当前</span>}
                <span className="grow" />
                <span className="muted small">{g.panes.length} 个</span>
                <button className="icon-btn" title={`关闭「${g.name}」的全部终端`} onClick={() => closeAll([g.key], `「${g.name}」的全部终端`)}>
                  <Icon name="trash" size={13} />
                </button>
              </div>
              {g.panes.map(({ pane }) => {
                const m = meta[pane];
                const s = status(m);
                const live = paneLive(m);
                const title = m.run ? m.label : m.title || m.label;
                return (
                  <div key={pane} className={`terms-row${live ? "" : " ended"}`} onDoubleClick={() => go(pane)} title={m.run ? `${m.cwd}\n${m.run}` : m.cwd}>
                    <Icon name={m.run ? "play" : "terminal"} size={13} className={m.run && live ? "term-run-icon" : undefined} />
                    <div className="terms-row-text">
                      <div className="ellipsis">{title}</div>
                      <div className="mono muted ellipsis terms-row-sub">{m.run ? m.run.trim().split(/\r?\n/)[0] : m.cwd}</div>
                    </div>
                    <span className={`terms-status ${s.cls}`}>{s.text}</span>
                    <button className="btn sm ghost" onClick={() => go(pane)}>前往</button>
                    {m.run && m.runState === "running" && (
                      <button className="icon-btn" title="停止运行" onClick={() => st.stopRun(pane)}>
                        <Icon name="stop" size={12} />
                      </button>
                    )}
                    <button className="icon-btn" title="关闭此终端" onClick={() => st.closePane(pane)}>
                      <Icon name="x" size={13} />
                    </button>
                  </div>
                );
              })}
            </div>
          ))}
        </div>
      )}
    </Modal>
  );
}
