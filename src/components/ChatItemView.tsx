import { memo, useState } from "react";
import type { ChatItem, ToolCall } from "../lib/types";
import { baseName } from "../lib/util";
import { InlineEdit } from "./DiffView";
import { AttachmentChip } from "./Attachments";
import { Icon } from "./Icon";
import { Markdown } from "./Markdown";

const TOOL_ICON: Record<string, string> = {
  Bash: "terminal", Shell: "terminal", Read: "file", Edit: "edit", MultiEdit: "edit", Write: "edit", NotebookEdit: "edit",
  Grep: "search", Glob: "search", WebFetch: "link", WebSearch: "search", TodoWrite: "check", Task: "spark", Agent: "spark",
};

function ToolBody({ tool }: { tool: ToolCall }) {
  const inp = tool.input ?? {};
  let body = null;
  if ((tool.name === "Edit" && typeof inp.old_string === "string") || tool.name === "MultiEdit") {
    const edits = tool.name === "MultiEdit" ? inp.edits ?? [] : [inp];
    body = edits.map((e: any, i: number) => <InlineEdit key={i} oldText={e.old_string ?? ""} newText={e.new_string ?? ""} />);
  } else if (tool.name === "Write" && typeof inp.content === "string") {
    body = <InlineEdit oldText="" newText={inp.content} />;
  } else if (tool.name === "Edit" && Array.isArray(inp)) {
    body = <ul className="tool-files">{inp.map((c: any, i: number) => <li key={i}><span className={`kind ${c.kind}`}>{c.kind}</span> {c.path}</li>)}</ul>;
  } else if (tool.name === "TodoWrite") {
    const todos: any[] = Array.isArray(inp) ? inp : inp.todos ?? [];
    body = (
      <ul className="todos">
        {todos.map((t, i) => {
          const done = t.status === "completed" || t.completed === true;
          return <li key={i} className={done ? "done" : t.status === "in_progress" ? "doing" : ""}>{done ? "☑" : "☐"} {t.content ?? t.text}</li>;
        })}
      </ul>
    );
  } else if (tool.name === "Bash" || tool.name === "Shell") {
    body = <pre className="tool-pre cmd">$ {inp.command}</pre>;
  } else if (inp && Object.keys(inp).length) {
    body = <pre className="tool-pre">{JSON.stringify(inp, null, 2)}</pre>;
  }
  return (
    <div className="tool-body">
      {body}
      {tool.output && <pre className={`tool-pre out ${tool.status === "error" ? "err" : ""}`}>{tool.output}</pre>}
    </div>
  );
}

function UserMessage({ item }: { item: ChatItem }) {
  const text = item.text ?? "";
  // A leading `/name` invoked a skill or prompt command.
  const m = /^\/(\S+)/.exec(text);
  return (
    <div className="msg user">
      <div className="user-stack">
        {item.attachments?.length ? (
          <div className="att-row end">
            {item.attachments.map((a) => <AttachmentChip key={a.path} att={a} name={a.name} mime={a.mime} size={a.size} />)}
          </div>
        ) : null}
        {text && (
          <div className="bubble pre-wrap">
            {m ? (
              <>
                <span className="skill-tag">/{m[1]}</span>
                {text.slice(m[0].length)}
              </>
            ) : (
              text
            )}
          </div>
        )}
      </div>
    </div>
  );
}

export const ChatItemView = memo(function ChatItemView({ item }: { item: ChatItem }) {
  const [open, setOpen] = useState(false);
  switch (item.kind) {
    case "user":
      return <UserMessage item={item} />;
    case "assistant":
      return <div className="msg assistant"><Markdown text={item.text ?? ""} /></div>;
    case "reasoning":
      return (
        <div className="msg reasoning" onClick={() => setOpen(!open)}>
          <span className="muted">💭 思考{open ? "" : "（点击展开）"}</span>
          {open && <div className="pre-wrap">{item.text}</div>}
        </div>
      );
    case "tool": {
      const t = item.tool!;
      const isTodo = t.name === "TodoWrite";
      const title = t.files?.length && t.name !== "Edit" ? baseName(t.files[0]) : t.title;
      return (
        <div className={`tool ${t.status}`}>
          <div className="tool-head" onClick={() => setOpen(!open)}>
            <Icon name={TOOL_ICON[t.name] ?? (t.name.startsWith("mcp") ? "link" : "spark")} size={13} />
            <span className="tool-name">{t.name}</span>
            <span className="tool-title ellipsis" title={t.title}>{title}</span>
            <span className={`tool-status ${t.status}`}>
              {t.status === "running" ? <span className="spinner" /> : t.status === "ok" ? "✓" : t.status === "cancelled" ? "⨯" : "!"}
            </span>
          </div>
          {(open || (isTodo && t.status !== "running")) && <ToolBody tool={t} />}
        </div>
      );
    }
    case "notice":
      return <div className={`notice ${item.level}`}><span className="pre-wrap">{item.text}</span></div>;
    case "turn": {
      const s = item.stats;
      if (!s) return null;
      const parts = [
        s.durationMs ? `${(s.durationMs / 1000).toFixed(1)}s` : null,
        s.inputTokens || s.outputTokens ? `${s.inputTokens.toLocaleString()} → ${s.outputTokens.toLocaleString()} tokens` : null,
        s.costUsd ? `$${s.costUsd.toFixed(4)}` : null,
      ].filter(Boolean);
      return <div className="turn-end">{s.ok ? "完成" : "失败"}{parts.length ? ` · ${parts.join(" · ")}` : ""}</div>;
    }
  }
});
