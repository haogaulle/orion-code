import { api } from "../lib/api";
import { run, useStore } from "../lib/store";
import { Icon } from "./Icon";

const ICONS: Record<string, string> = { vscode: "code", chatgpt: "spark" };

/** Buttons to open a path in VS Code / ChatGPT / file manager (+ custom openers). */
export function OpenWith({ path, workspaceId, compact }: { path: string; workspaceId?: string; compact?: boolean }) {
  const openers = useStore((s) => s.settings?.openers ?? []);
  return (
    <div className="open-with">
      {openers.map((o) => (
        <button key={o.id} className="btn sm" title={`用 ${o.name} 打开`} onClick={() => run(() => api.openPath(path, o.id, workspaceId))}>
          <Icon name={ICONS[o.id] ?? "link"} size={14} /> {!compact && o.name}
        </button>
      ))}
      <button className="btn sm" title="在文件管理器中打开" onClick={() => run(() => api.openPath(path, "explorer"))}>
        <Icon name="folder" size={14} /> {!compact && "资源管理器"}
      </button>
    </div>
  );
}
