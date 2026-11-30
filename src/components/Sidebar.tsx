import { useState } from "react";
import { useStore } from "../lib/store";
import { CreateWorkspaceDialog } from "./CreateWorkspaceDialog";
import { Icon } from "./Icon";
import { ImportRepoDialog } from "./ImportRepoDialog";
import { SettingsDialog } from "./SettingsDialog";

export function Sidebar() {
  const { repos, workspaces, sessions, selection, select } = useStore();
  const [dialog, setDialog] = useState<"import" | "workspace" | "settings" | null>(null);
  const [filter, setFilter] = useState("");

  const running = (kind: "repo" | "workspace", id: string) =>
    sessions.some((s) => s.scope.kind === kind && s.scope.id === id && s.status === "running");
  const f = filter.toLowerCase();

  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="logo">✦</div>
        <span>Orion Code</span>
      </div>
      <div className="side-search">
        <Icon name="search" size={13} />
        <input placeholder="搜索仓库 / 工作区" value={filter} onChange={(e) => setFilter(e.target.value)} />
      </div>

      <div className="side-section">
        <div className="side-head">
          <span>工作区</span>
          <button className="icon-btn" title="新建工作区" onClick={() => setDialog("workspace")}><Icon name="plus" size={14} /></button>
        </div>
        {workspaces.filter((w) => w.name.toLowerCase().includes(f)).map((w) => (
          <div
            key={w.id}
            className={`side-item ${selection?.kind === "workspace" && selection.id === w.id ? "active" : ""}`}
            onClick={() => select({ kind: "workspace", id: w.id })}
          >
            <Icon name="workspace" size={15} />
            <div className="side-text">
              <div className="ellipsis">{w.name}</div>
              <div className="side-sub ellipsis">{w.items.map((i) => i.name).join(" · ") || "空"}</div>
            </div>
            {running("workspace", w.id) && <span className="pulse" title="有会话正在运行" />}
          </div>
        ))}
        {workspaces.length === 0 && <div className="side-empty">从一个或多个仓库拉出工作树，组成工作区</div>}
      </div>

      <div className="side-section grow">
        <div className="side-head">
          <span>仓库</span>
          <button className="icon-btn" title="导入仓库" onClick={() => setDialog("import")}><Icon name="plus" size={14} /></button>
        </div>
        {repos.filter((r) => r.name.toLowerCase().includes(f)).map((r) => (
          <div
            key={r.id}
            className={`side-item ${selection?.kind === "repo" && selection.id === r.id ? "active" : ""}`}
            onClick={() => select({ kind: "repo", id: r.id })}
            title={r.path}
          >
            <Icon name="repo" size={15} />
            <div className="side-text">
              <div className="ellipsis">{r.name}</div>
            </div>
            {running("repo", r.id) && <span className="pulse" title="有会话正在运行" />}
          </div>
        ))}
        {repos.length === 0 && <div className="side-empty">通过本地目录或 Git 链接导入仓库</div>}
      </div>

      <div className="side-foot">
        <button className="btn ghost" onClick={() => setDialog("settings")}><Icon name="settings" size={15} /> 设置</button>
      </div>

      {dialog === "import" && <ImportRepoDialog onClose={() => setDialog(null)} />}
      {dialog === "workspace" && <CreateWorkspaceDialog onClose={() => setDialog(null)} />}
      {dialog === "settings" && <SettingsDialog onClose={() => setDialog(null)} />}
    </aside>
  );
}
