import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Text } from "@codemirror/state";
import { api } from "../lib/api";
import { scopeRoot, useFiles, type Buffer } from "../lib/files";
import { resolvePath, type LinkTarget } from "../lib/links";
import { dirOf, isMarkdown, usePreview, type PreviewTarget } from "../lib/preview";
import { scopeKey } from "../lib/store";
import type { FileContent, Scope } from "../lib/types";
import { baseName, errMsg, relTo, uid } from "../lib/util";
import { CodeEditor } from "../components/CodeEditor";
import { FileLinkContext, Markdown } from "../components/Markdown";
import { Icon } from "../components/Icon";
import { Loading } from "../components/Loading";

const noop = () => {};

/** Read-only view of a file (inside or outside the scope) in the chat's side panel. */
export function FilePreview({ scope, target }: { scope: Scope; target: PreviewTarget }) {
  const key = scopeKey(scope);
  const md = isMarkdown(target.path);
  const [mode, setMode] = useState<"preview" | "source">(md ? "preview" : "source");
  const [content, setContent] = useState<FileContent | null>(null);
  const [error, setError] = useState("");
  const [version, setVersion] = useState(0);
  const [reveal, setReveal] = useState(0);
  const buf = useRef<Buffer | null>(null);
  /** Jump asked for before the file was loaded. */
  const pending = useRef<Buffer["reveal"]>(undefined);
  const seq = useRef(0);

  const load = useCallback(() => {
    const id = ++seq.current;
    setError("");
    api
      .fsRead(dirOf(target.path), baseName(target.path))
      .then((c) => {
        if (id !== seq.current) return;
        buf.current = c.kind === "text" ? { id: uid(), saved: Text.of((c.text ?? "").split(/\r\n|\r|\n/)), reveal: pending.current } : null;
        pending.current = undefined;
        setContent(c);
        setVersion((v) => v + 1);
      })
      .catch((e) => id === seq.current && (setContent(null), setError(errMsg(e))));
  }, [target.path]);
  useEffect(load, [load]);

  // Every request (also again for the same file) jumps to its lines. In markdown
  // preview the jump waits in the buffer until the source view is shown.
  useEffect(() => {
    if (!target.line) return;
    const r = { line: target.line, endLine: target.endLine, col: target.col };
    if (buf.current) buf.current.reveal = r;
    else pending.current = r;
    setReveal((n) => n + 1);
  }, [target.n]); // eslint-disable-line react-hooks/exhaustive-deps

  const root = scopeRoot(scope);
  const rel = root ? relTo(root, target.path) : null;
  const close = () => usePreview.getState().close(key);

  // Links inside a markdown file are relative to that file.
  const onLink = useCallback(
    (t: Extract<LinkTarget, { kind: "file" }>) => usePreview.getState().open(key, { path: resolvePath(dirOf(target.path), t.path), line: t.line, endLine: t.endLine, col: t.col }),
    [key, target.path],
  );

  const body = useMemo(() => {
    if (error) return <div className="empty">无法读取文件<div className="muted file-preview-err">{error}</div></div>;
    if (!content) return <Loading />;
    if (content.kind === "image" && content.dataUrl) return <div className="file-preview-image"><img src={content.dataUrl} alt={baseName(target.path)} /></div>;
    if (content.kind === "large") return <div className="empty">文件太大，无法预览</div>;
    if (content.kind !== "text" || !buf.current) return <div className="empty">二进制文件，无法预览</div>;
    if (md && mode === "preview")
      return (
        <div className="file-preview-md">
          <FileLinkContext.Provider value={onLink}>
            <Markdown text={content.text ?? ""} doc />
          </FileLinkContext.Provider>
        </div>
      );
    return (
      <div className="file-preview-code">
        <CodeEditor key={`${buf.current.id}:${version}`} buf={buf.current} name={baseName(target.path)} wrap={false} readOnly reveal={reveal} onDirty={noop} onCursor={noop} />
      </div>
    );
  }, [error, content, md, mode, version, reveal, onLink, target.path]);

  const loc = target.line ? `:${target.line}${target.endLine ? `-${target.endLine}` : ""}` : "";
  return (
    <aside className="changes-panel file-preview">
      <div className="file-preview-head">
        <Icon name="file" size={13} />
        <div className="file-preview-title">
          <div className="ellipsis"><b>{baseName(target.path)}</b><span className="muted">{loc}</span></div>
          <div className="file-preview-path ellipsis" title={target.path}>{target.path}</div>
        </div>
        {md && (
          <div className="seg-tabs sm">
            <button className={mode === "preview" ? "on" : ""} onClick={() => setMode("preview")}>预览</button>
            <button className={mode === "source" ? "on" : ""} onClick={() => setMode("source")}>源码</button>
          </div>
        )}
        <button className="icon-btn" title="重新加载" onClick={load}><Icon name="refresh" size={13} /></button>
        {root && rel && (
          <button
            className="icon-btn"
            title="在「文件」中打开（可编辑）"
            onClick={() => useFiles.getState().openFile(key, root, rel, { pin: true, show: true, reveal: target.line ? { line: target.line, endLine: target.endLine, col: target.col } : undefined })}
          >
            <Icon name="edit" size={13} />
          </button>
        )}
        <button className="icon-btn" title="关闭预览，返回改动面板" onClick={close}><Icon name="x" size={13} /></button>
      </div>
      <div className="file-preview-body">{body}</div>
    </aside>
  );
}
